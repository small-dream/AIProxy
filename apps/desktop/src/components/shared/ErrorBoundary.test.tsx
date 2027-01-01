import { render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { AppProviders } from "@/app/providers/AppProviders";

import { ErrorBoundary } from "./ErrorBoundary";

function ThrowingChild(): never {
  throw new Error("render exploded");
}

describe("ErrorBoundary", () => {
  beforeEach(() => {
    window.__AIPROXY_DEV_LOGS__ = [];
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("logs a bounded structured render error and shows the fallback", () => {
    const consoleError = vi.spyOn(console, "error").mockImplementation(() => {});

    render(
      <AppProviders>
        <ErrorBoundary>
          <ThrowingChild />
        </ErrorBoundary>
      </AppProviders>,
    );

    expect(screen.getByText("render exploded")).toBeInTheDocument();
    const entry = window.__AIPROXY_DEV_LOGS__?.find(
      (candidate) =>
        candidate.component === "ui.error_boundary" && candidate.event === "render_error",
    );
    expect(entry).toEqual(
      expect.objectContaining({
        level: "error",
        context: expect.objectContaining({
          errorName: "Error",
          errorMessage: "render exploded",
        }),
      }),
    );
    expect(typeof entry?.context.componentStack).toBe("string");
    expect(consoleError).toHaveBeenCalled();
  });
});
