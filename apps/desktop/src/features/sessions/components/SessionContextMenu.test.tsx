import { act, fireEvent, render, screen } from "@testing-library/react";
import type { SessionSummary } from "@aiproxy/shared-types";
import { describe, expect, it, vi } from "vitest";

import { AppProviders } from "@/app/providers/AppProviders";
import { beginSessionRepeat, finishSessionRepeat } from "@/features/sessions/use-session-repeat";

import { SessionContextMenu } from "./SessionContextMenu";

function createSessionSummary(overrides: Partial<SessionSummary> = {}): SessionSummary {
  return {
    durationMs: 48,
    finishedAt: "2026-04-21T10:00:03.000Z",
    host: "api.example.com",
    id: "session-1",
    method: "GET",
    path: "/users",
    protocol: "https",
    responseMimeType: "application/json",
    sizeBytes: 512,
    startedAt: "2026-04-21T10:00:00.000Z",
    statusCode: 200,
    url: "https://api.example.com/users",
    ...overrides,
  };
}

function menuProps() {
  return {
    anchorPosition: { left: 20, top: 20 },
    isHostFocused: false,
    isHostIgnored: false,
    isMarked: false,
    isPinned: false,
    onToggleMark: vi.fn(),
    onTogglePin: vi.fn(),
    onClearOthers: vi.fn(),
    onClose: vi.fn(),
    onCompose: vi.fn(),
    onCompareWith: vi.fn(),
    onCopyCurl: vi.fn(),
    onCopyRequest: vi.fn(),
    onCopyResponse: vi.fn(),
    onCopyUrl: vi.fn(),
    onCreateMapLocal: vi.fn(),
    onCreateRewrite: vi.fn(),
    onCreateThrottleRule: vi.fn(),
    onExportSession: vi.fn(),
    onFocusHost: vi.fn(),
    onGoToBreakpoints: vi.fn(),
    onGoToRules: vi.fn(),
    onIgnoreHost: vi.fn(),
    onRepeat: vi.fn(),
    onSaveResponse: vi.fn(),
    onSaveToCollection: vi.fn(),
    onSetCompareBase: vi.fn(),
    onStopIgnoringHost: vi.fn(),
    onUnfocusHost: vi.fn(),
    session: createSessionSummary(),
  };
}

describe("SessionContextMenu", () => {
  it("offers exporting the selected request", () => {
    const props = menuProps();
    render(
      <AppProviders>
        <SessionContextMenu {...props} />
      </AppProviders>,
    );

    fireEvent.click(screen.getByText("Export Request"));

    expect(props.onExportSession).toHaveBeenCalledWith(props.session);
  });

  it("disables Clear Others for a temporary Repeat row", () => {
    const props = menuProps();
    render(
      <AppProviders>
        <SessionContextMenu {...props} session={createSessionSummary({ id: "pending-repeat-1" })} />
      </AppProviders>,
    );

    const item = screen.getByRole("menuitem", { name: "Clear Others" });
    expect(item).toHaveAttribute("aria-disabled", "true");
    fireEvent.click(item);
    expect(props.onClearOthers).not.toHaveBeenCalled();
  });

  it("offers separate actions for a pinned, unmarked request", () => {
    const props = menuProps();
    render(
      <AppProviders>
        <SessionContextMenu {...props} isPinned />
      </AppProviders>,
    );

    fireEvent.click(screen.getByRole("menuitem", { name: "Unpin" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Mark Request" }));

    expect(props.onTogglePin).toHaveBeenCalledWith(props.session);
    expect(props.onToggleMark).toHaveBeenCalledWith(props.session);
  });

  // P2 4.3-9: copy actions hydrate session details asynchronously and can
  // reject; the menu must absorb that rejection instead of leaking an
  // unhandled promise rejection (Vitest fails the suite on those).
  it("does not leak rejections from async actions", async () => {
    const handleCopyUrl = vi.fn(() => Promise.reject(new Error("clipboard denied")));

    render(
      <AppProviders>
        <SessionContextMenu {...menuProps()} onCopyUrl={handleCopyUrl} />
      </AppProviders>,
    );

    fireEvent.click(screen.getByText("Copy URL"));
    // Flush microtasks so the rejected promise settles inside the test.
    await Promise.resolve();
    await Promise.resolve();

    expect(handleCopyUrl).toHaveBeenCalledTimes(1);
  });

  it("disables Repeat while that session's repeat is in flight and re-enables after it settles", () => {
    const handleRepeat = vi.fn();
    const session = createSessionSummary();
    beginSessionRepeat(session.id);
    try {
      render(
        <AppProviders>
          <SessionContextMenu {...menuProps()} onRepeat={handleRepeat} session={session} />
        </AppProviders>,
      );

      const pendingItem = screen.getByRole("menuitem", { name: "Repeat" });
      expect(pendingItem).toHaveAttribute("aria-disabled", "true");
      fireEvent.click(pendingItem);
      expect(handleRepeat).not.toHaveBeenCalled();

      act(() => {
        finishSessionRepeat(session.id);
      });

      const enabledItem = screen.getByRole("menuitem", { name: "Repeat" });
      expect(enabledItem).not.toHaveAttribute("aria-disabled", "true");
      fireEvent.click(enabledItem);
      expect(handleRepeat).toHaveBeenCalledWith(session);
    } finally {
      finishSessionRepeat(session.id);
    }
  });
});
