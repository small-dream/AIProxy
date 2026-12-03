import type { AgentThrottleEndpoint } from "@aiproxy/shared-types";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";

import { AppProviders } from "@/app/providers/AppProviders";
import * as commands from "@/services/commands";

import { ThrottlingPage } from ".";

const workspaceId = "workspace-preview";

function endpoint(ruleId: string, method: string | null): AgentThrottleEndpoint {
  return {
    ruleId,
    workspaceId,
    url: `https://api.example.test/${ruleId}`,
    method,
    enabled: true,
    latencyMs: 300,
    uploadKbps: 320,
    downloadKbps: 0,
    packetLossPercent: 1.2,
    expiresAt: new Date(Date.now() + 600_000).toISOString(),
  };
}

async function renderThrottlingPage() {
  const status = await commands.getBootstrapStatus();
  vi.spyOn(commands, "getBootstrapStatus").mockResolvedValue({
    ...status,
    activeWorkspaceId: workspaceId,
  });
  render(
    <AppProviders>
      <MemoryRouter>
        <ThrottlingPage />
      </MemoryRouter>
    </AppProviders>,
  );
  return await screen.findByRole("region", { name: "Agent endpoint throttle rules" });
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("desktop Agent endpoint throttle controls", () => {
  it("stops one rule in the active workspace while workspace-wide throttling is off", async () => {
    const remaining = endpoint("remaining", null);
    const list = vi
      .spyOn(commands, "listAgentThrottleEndpoints")
      .mockResolvedValue([endpoint("checkout", "GET"), remaining]);
    const stop = vi.spyOn(commands, "stopAgentThrottleEndpoints").mockImplementation(async () => {
      list.mockResolvedValue([remaining]);
      return 1;
    });
    const panel = within(await renderThrottlingPage());

    fireEvent.click(
      await panel.findByRole("button", {
        name: "Stop throttling GET https://api.example.test/checkout",
      }),
    );

    expect(list).toHaveBeenCalledWith(workspaceId);
    expect(screen.getByText("Workspace-wide throttling off")).toBeInTheDocument();
    await waitFor(() => expect(panel.queryByText("https://api.example.test/checkout")).toBeNull());
    expect(stop).toHaveBeenCalledWith({ scope: "endpoint", workspaceId, ruleId: "checkout" });
    expect(panel.getByText("https://api.example.test/remaining")).toBeInTheDocument();
  });

  it("stops all Agent endpoint rules in the active workspace", async () => {
    const list = vi
      .spyOn(commands, "listAgentThrottleEndpoints")
      .mockResolvedValue([endpoint("checkout", "GET")]);
    const stop = vi.spyOn(commands, "stopAgentThrottleEndpoints").mockImplementation(async () => {
      list.mockResolvedValue([]);
      return 1;
    });
    const panel = within(await renderThrottlingPage());

    fireEvent.click(
      await panel.findByRole("button", { name: "Stop all Agent endpoint rules in this workspace" }),
    );

    expect(await panel.findByText("Active in this workspace: 0")).toBeInTheDocument();
    expect(stop).toHaveBeenCalledWith({ scope: "workspace", workspaceId });
  });
});
