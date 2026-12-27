import { describe, expect, it } from "vitest";

import { colorTokens, radiusTokens, spacingTokens } from "./index";

function relativeLuminance(hex: string) {
  const channel = (start: number) => {
    const value = Number.parseInt(hex.slice(start, start + 2), 16) / 255;
    return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5);
}

describe("colorTokens", () => {
  it("defines both light and dark palettes", () => {
    expect(colorTokens.light.primary).toBe("#2563EB");
    expect(colorTokens.dark.surface).toBe("#151B23");
  });

  for (const mode of ["light", "dark"] as const) {
    const palette = colorTokens[mode];
    for (const role of [
      "textPrimary",
      "textSecondary",
      "success",
      "warning",
      "error",
      "info",
    ] as const) {
      it.each(["surface", "background", "surfaceVariant"] as const)(
        `keeps ${mode} ${role} readable on %s`,
        (surface) => {
          const foreground = relativeLuminance(palette[role]);
          const background = relativeLuminance(palette[surface]);

          const ratio =
            (Math.max(foreground, background) + 0.05) /
            (Math.min(foreground, background) + 0.05);

          expect(ratio).toBeGreaterThanOrEqual(4.5);
        },
      );
    }
  }
});

describe("spacingTokens", () => {
  it("keeps the 4pt scale for small spacing", () => {
    expect(spacingTokens.xs).toBe(4);
    expect(spacingTokens.sm).toBe(8);
  });
});

describe("radiusTokens", () => {
  it("uses the documented control radius", () => {
    expect(radiusTokens.control).toBe(8);
  });
});

