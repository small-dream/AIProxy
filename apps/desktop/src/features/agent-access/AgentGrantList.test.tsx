import { render, screen } from "@testing-library/react";
import type { AgentGrant, AgentAccessGrantList } from "@aiproxy/shared-types";
import { describe, expect, it, vi } from "vitest";

import { AppProviders } from "@/app/providers/AppProviders";

import { AgentGrantList } from "./AgentGrantList";

function grant(overrides: Partial<AgentGrant>): AgentGrant {
  return {
    actionFingerprint: "sha256:a",
    actionSummary: "Read the response body",
    agentInstanceId: "mcp-test",
    approvalOption: "once",
    approvalOptions: ["once"],
    approvedAt: null,
    capability: "readBodies",
    clientName: "Codex",
    clientVersion: "1.0",
    createdAt: "2026-11-06T00:00:00Z",
    expiresAt: "2026-11-06T00:01:00Z",
    id: "grant-1",
    maxUses: 1,
    nonIdempotent: false,
    reason: "Inspect the response",
    remainingUses: 1,
    requestId: "grant-1",
    resourcePolicy: null,
    scope: {},
    status: "approved",
    ...overrides,
  };
}

function list(grants: AgentGrant[]): AgentAccessGrantList {
  return { grants, pendingCount: 0, storePath: "/tmp/agent-grants.json" };
}

describe("AgentGrantList", () => {
  it("shows the change covered by a patch verification grant", () => {
    render(
      <AppProviders>
        <AgentGrantList
          data={list([grant({ scope: { changeId: "change-1" } })])}
          onRefresh={vi.fn()}
          onRevoke={vi.fn()}
        />
      </AppProviders>,
    );

    expect(screen.getByText(/Change change-1/)).toBeInTheDocument();
  });

  it("shows the approved workspace, method and matching URL for a patch", () => {
    const matchUrl = "https://api.example.test:8443/items?view=full";
    render(
      <AppProviders>
        <AgentGrantList
          data={list([
            grant({ scope: { workspaceId: "workspace-a", methods: ["GET"], matchUrl } }),
          ])}
          onRefresh={vi.fn()}
          onRevoke={vi.fn()}
        />
      </AppProviders>,
    );

    const scope = screen.getByText(/workspace-a/);
    expect(scope).toHaveTextContent(matchUrl);
    expect(scope).toHaveTextContent("GET");
  });

  it("shows unknown and denied history states with warnings", () => {
    render(
      <AppProviders>
        <AgentGrantList
          data={list([
            grant({ id: "unknown", requestId: "unknown", status: "unknown" }),
            grant({ id: "denied", requestId: "denied", status: "denied" }),
          ])}
          onRefresh={vi.fn()}
          onRevoke={vi.fn()}
        />
      </AppProviders>,
    );

    expect(screen.getByText("Result unknown")).toBeInTheDocument();
    expect(screen.getByText(/the action may already have run/i)).toBeInTheDocument();
    expect(screen.getByText("Denied")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Revoke" })).not.toBeInTheDocument();
  });
});
