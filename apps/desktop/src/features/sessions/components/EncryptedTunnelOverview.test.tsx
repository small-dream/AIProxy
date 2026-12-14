import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { AppProviders } from "@/app/providers/AppProviders";
import {
  buildEncryptedTunnelGroups,
  type EncryptedTunnelGroup,
} from "@/features/sessions/encrypted-tunnels.helpers";
import type { EncryptedTunnelSummary } from "@aiproxy/shared-types";

import { EncryptedTunnelOverview } from "./EncryptedTunnelOverview";

function buildTunnel(overrides: Partial<EncryptedTunnelSummary> = {}): EncryptedTunnelSummary {
  return {
    id: "tunnel-1",
    workspaceId: "default",
    host: "graph.facebook.com",
    port: 443,
    reason: "includeMiss",
    status: "completed",
    startedAt: "2026-12-14T05:59:38.000Z",
    lastActivityAt: "2026-12-14T06:01:45.000Z",
    finishedAt: "2026-12-14T06:01:45.000Z",
    connectMs: 162,
    sentBytes: 9_595,
    receivedBytes: 9_595,
    ...overrides,
  };
}

function buildGroup(tunnels: EncryptedTunnelSummary[]): EncryptedTunnelGroup {
  return buildEncryptedTunnelGroups(tunnels)[0]!;
}

function renderOverview(group: EncryptedTunnelGroup) {
  return render(
    <AppProviders>
      <EncryptedTunnelOverview group={group} />
    </AppProviders>,
  );
}

describe("EncryptedTunnelOverview", () => {
  it("shows the Include-miss explanation and aggregated connection counters", () => {
    const group = buildGroup([
      buildTunnel({ id: "a" }),
      buildTunnel({ id: "b", connectMs: 162, sentBytes: 9_145, status: "active" }),
      buildTunnel({ id: "c", connectMs: 162, status: "failed" }),
    ]);

    renderOverview(group);

    expect(screen.getAllByText("graph.facebook.com:443").length).toBeGreaterThan(0);
    expect(
      screen.getByText(
        "When this connection was established, the host did not match an enabled Include rule.",
      ),
    ).toBeInTheDocument();
    expect(screen.getByText("CONNECT / TCP")).toBeInTheDocument();
    expect(screen.getAllByText("3").length).toBeGreaterThan(0);
    expect(screen.getAllByText("1").length).toBeGreaterThan(0);
    expect(screen.getByText("162 ms")).toBeInTheDocument();
    expect(screen.getAllByText("2 min 7 s").length).toBeGreaterThan(0);
  });

  it("formats byte counters with units and hides the Interrupted row at zero", () => {
    const single = buildGroup([buildTunnel({ sentBytes: 19_189, receivedBytes: 58_921 })]);
    const { unmount } = renderOverview(single);

    expect(screen.getByText("18.74 KB")).toBeInTheDocument();
    expect(screen.getByText("57.54 KB")).toBeInTheDocument();
    expect(screen.getAllByText("76.28 KB").length).toBeGreaterThan(0);
    expect(screen.queryByText("Interrupted")).not.toBeInTheDocument();
    unmount();

    const withInterrupted = buildGroup([
      buildTunnel({ id: "a", status: "completed" }),
      buildTunnel({ id: "b", status: "interrupted" }),
    ]);
    renderOverview(withInterrupted);
    expect(screen.getByText("Interrupted")).toBeInTheDocument();
  });
});
