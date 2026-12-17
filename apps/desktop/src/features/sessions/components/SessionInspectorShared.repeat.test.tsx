import { act, fireEvent, render, screen } from "@testing-library/react";
import type { SessionSummary } from "@aiproxy/shared-types";
import { afterEach, describe, expect, it, vi } from "vitest";

import { AppProviders } from "@/app/providers/AppProviders";
import { beginSessionRepeat, finishSessionRepeat } from "@/features/sessions/use-session-repeat";

import { InspectorSummaryBar } from "./SessionInspectorShared";

function createSessionSummary(): SessionSummary {
  return {
    durationMs: 48,
    finishedAt: "2026-08-23T10:00:03.000Z",
    host: "api.example.com",
    id: "session-repeat-pending",
    method: "GET",
    path: "/users",
    protocol: "https",
    responseMimeType: "application/json",
    sizeBytes: 512,
    startedAt: "2026-08-23T10:00:00.000Z",
    statusCode: 200,
    url: "https://api.example.com/users",
  };
}

describe("InspectorSummaryBar repeat pending state", () => {
  afterEach(() => {
    finishSessionRepeat("session-repeat-pending");
  });

  it("disables Repeat while that session is in flight and re-enables afterwards", () => {
    const session = createSessionSummary();
    const onRepeat = vi.fn();
    beginSessionRepeat(session.id);

    render(
      <AppProviders>
        <InspectorSummaryBar detail={undefined} onRepeat={onRepeat} session={session} />
      </AppProviders>,
    );

    const pendingButton = screen.getByRole("button", { name: "Repeat" });
    expect(pendingButton).toBeDisabled();
    fireEvent.click(pendingButton);
    expect(onRepeat).not.toHaveBeenCalled();

    act(() => {
      finishSessionRepeat(session.id);
    });

    const enabledButton = screen.getByRole("button", { name: "Repeat" });
    expect(enabledButton).toBeEnabled();
    fireEvent.click(enabledButton);
    expect(onRepeat).toHaveBeenCalledTimes(1);
  });
});
