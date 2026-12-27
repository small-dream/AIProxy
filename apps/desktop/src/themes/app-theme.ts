import { alpha, createTheme, type PaletteMode } from "@mui/material/styles";
import { colorTokens, radiusTokens } from "@aiproxy/ui-tokens";

import type { ThemePreference } from "@/app/store/app-preferences.store";
import {
  defaultAppFontSize,
  getAppFontFamily,
  type AppFontPreference,
  getContentFontFamily,
  type ContentFontPreference,
  type FontLocale,
} from "@/themes/fonts";

export function resolveThemeMode(
  preference: ThemePreference,
  systemPrefersDark: boolean | undefined,
): PaletteMode {
  if (preference === "light" || preference === "dark") {
    return preference;
  }

  return systemPrefersDark ? "dark" : "light";
}

/**
 * The colour of a text selection. Custom highlights (for example the range the
 * JSON text view paints while its context menu is open) reuse it so a highlight
 * drawn by a component is indistinguishable from the platform selection.
 */
export function getSelectionHighlightColor(mode: PaletteMode) {
  const colors = colorTokens[mode];
  return alpha(colors.primary, mode === "dark" ? 0.34 : 0.2);
}

export function getSyntaxColors(mode: PaletteMode) {
  return mode === "dark"
    ? {
        boolean: "#C3A6FF",
        key: "#8FC7FF",
        null: "#C3A6FF",
        number: "#F5B779",
        property: "#8FC7FF",
        string: "#85DABA",
        type: "#74D1EE",
        value: "#85DABA",
      }
    : {
        boolean: "#6A3BB2",
        key: "#154E9C",
        null: "#6A3BB2",
        number: "#994111",
        property: "#154E9C",
        string: "#096546",
        type: "#08607E",
        value: "#096546",
      };
}

export function createAppTheme(
  mode: PaletteMode,
  locale: FontLocale,
  fontPreference: AppFontPreference,
  contentFontPreference: ContentFontPreference,
  uiCustomFontFamily: string,
  contentCustomFontFamily: string,
  fontSize: number,
) {
  const colors = colorTokens[mode];
  const dark = mode === "dark";
  const selected = alpha(colors.primary, dark ? 0.15 : 0.08);
  const selectedHover = alpha(colors.primary, dark ? 0.21 : 0.12);
  const selectedText = dark ? colors.primary : "#184CB6";
  const focusRing = `2px solid ${colors.primary}`;
  const overlayShadow = dark
    ? "0 4px 12px rgba(0, 0, 0, 0.24), 0 14px 36px rgba(0, 0, 0, 0.32)"
    : "0 2px 6px rgba(18, 32, 53, 0.06), 0 12px 32px rgba(18, 32, 53, 0.12)";
  const scaled = (px: number) => `${(px * fontSize) / (defaultAppFontSize * 16)}rem`;
  const fontFamily = getAppFontFamily(fontPreference, locale, uiCustomFontFamily);
  const contentFontFamily = getContentFontFamily(
    contentFontPreference,
    locale,
    fontPreference,
    uiCustomFontFamily,
    contentCustomFontFamily,
  );

  return createTheme({
    shape: {
      borderRadius: radiusTokens.control,
    },
    palette: {
      mode,
      primary: {
        main: colors.primary,
      },
      secondary: {
        main: colors.secondary,
      },
      background: {
        default: colors.background,
        paper: colors.surface,
      },
      divider: colors.outline,
      action: {
        active: colors.textSecondary,
        hover: alpha(colors.textPrimary, dark ? 0.07 : 0.045),
        selected,
        focus: alpha(colors.primary, dark ? 0.24 : 0.12),
        disabled: alpha(colors.textPrimary, dark ? 0.42 : 0.4),
        disabledBackground: alpha(colors.textPrimary, dark ? 0.09 : 0.055),
      },
      success: {
        main: colors.success,
      },
      warning: {
        main: colors.warning,
      },
      error: {
        main: colors.error,
      },
      info: {
        main: colors.info,
      },
      text: {
        primary: colors.textPrimary,
        secondary: colors.textSecondary,
      },
    },
    typography: {
      fontFamily,
      fontSize,
      fontWeightBold: 600,
      fontWeightMedium: 500,
      fontWeightRegular: 400,
      h4: {
        fontSize: scaled(24),
        fontWeight: 600,
        letterSpacing: locale === "en" ? "-0.025em" : 0,
        lineHeight: 4 / 3,
      },
      h6: {
        fontSize: scaled(17),
        fontWeight: 600,
        lineHeight: 1.4,
      },
      subtitle1: {
        fontSize: scaled(15),
        fontWeight: 600,
        lineHeight: 1.4,
      },
      subtitle2: {
        fontSize: scaled(13),
        fontWeight: 600,
        lineHeight: 1.5,
      },
      body1: {
        fontSize: scaled(14),
        letterSpacing: 0,
        lineHeight: 1.5,
      },
      body2: {
        fontSize: scaled(13),
        letterSpacing: 0,
        lineHeight: 1.5,
      },
      button: {
        fontWeight: 500,
        letterSpacing: 0,
        textTransform: "none",
      },
      caption: {
        fontSize: scaled(12),
        letterSpacing: 0,
        lineHeight: 1.5,
      },
    },
    components: {
      MuiCssBaseline: {
        styleOverrides: {
          ":root": {
            "--aiproxy-content-font-family": contentFontFamily,
            "--aiproxy-ui-font-family": fontFamily,
            "--aiproxy-selected-text": selectedText,
            colorScheme: mode,
          },
          "*, *::before, *::after": {
            boxSizing: "border-box",
          },
          "html, body, #root": {
            backgroundColor: colors.background,
            minHeight: "100%",
          },
          body: {
            color: colors.textPrimary,
            fontFamily,
            fontSynthesis: "none",
            textRendering: "auto",
            WebkitFontSmoothing: "antialiased",
          },
          "*": {
            scrollbarColor: `${alpha(colors.textSecondary, mode === "dark" ? 0.42 : 0.32)} transparent`,
            scrollbarWidth: "thin",
          },
          "*::-webkit-scrollbar": {
            height: 10,
            width: 10,
          },
          "*::-webkit-scrollbar-thumb": {
            backgroundClip: "padding-box",
            backgroundColor: alpha(colors.textSecondary, mode === "dark" ? 0.42 : 0.28),
            border: "3px solid transparent",
            borderRadius: 999,
          },
          "*::-webkit-scrollbar-thumb:hover": {
            backgroundColor: alpha(colors.textSecondary, mode === "dark" ? 0.58 : 0.42),
          },
          "::selection": {
            backgroundColor: getSelectionHighlightColor(mode),
          },
          "input, textarea, [contenteditable]": {
            caretColor: colors.primary,
          },
          "a:focus-visible": {
            outline: focusRing,
            outlineOffset: 1,
          },
        },
      },
      MuiAppBar: {
        styleOverrides: {
          root: {
            backgroundColor: alpha(colors.surface, mode === "dark" ? 0.86 : 0.92),
            backgroundImage: "none",
          },
        },
      },
      MuiPaper: {
        styleOverrides: {
          root: {
            backgroundImage: "none",
            borderRadius: radiusTokens.card,
          },
          outlined: {
            backgroundColor: colors.surface,
            borderColor: colors.outline,
            borderRadius: radiusTokens.card,
            boxShadow: "none",
          },
        },
      },
      MuiCard: {
        styleOverrides: {
          root: {
            backgroundImage: "none",
            borderRadius: radiusTokens.card,
          },
        },
      },
      MuiDialog: {
        styleOverrides: {
          paper: {
            backgroundImage: "none",
            borderRadius: radiusTokens.dialog,
            boxShadow: overlayShadow,
            outline: dark ? `1px solid ${colors.outline}` : undefined,
          },
        },
      },
      MuiDialogTitle: {
        styleOverrides: { root: { padding: "20px 24px 16px" } },
      },
      MuiDialogActions: {
        styleOverrides: { root: { padding: "12px 24px 20px" } },
      },
      MuiPopover: {
        styleOverrides: {
          paper: {
            boxShadow: overlayShadow,
            border: `1px solid ${colors.outline}`,
          },
        },
      },
      MuiMenu: {
        styleOverrides: { list: { padding: 4 } },
      },
      MuiMenuItem: {
        styleOverrides: {
          root: {
            borderRadius: 6,
            fontSize: scaled(13),
            paddingInline: 12,
            "&.Mui-selected": { backgroundColor: selected, color: selectedText },
            "&.Mui-selected:hover": { backgroundColor: selectedHover },
          },
        },
      },
      MuiTooltip: {
        styleOverrides: {
          tooltip: {
            backgroundColor: dark ? colors.surfaceVariant : colors.textPrimary,
            borderRadius: 6,
            boxShadow: overlayShadow,
            color: dark ? colors.textPrimary : colors.surface,
            fontSize: scaled(12),
            fontWeight: 400,
            lineHeight: 1.5,
            padding: "5px 9px",
          },
          arrow: { color: dark ? colors.surfaceVariant : colors.textPrimary },
        },
      },
      MuiDrawer: {
        styleOverrides: {
          paper: {
            backgroundImage: "none",
          },
        },
      },
      MuiDivider: {
        styleOverrides: {
          root: {
            borderColor: alpha(colors.outline, 0.8),
            opacity: 1,
          },
        },
      },
      MuiButtonBase: {
        styleOverrides: {
          root: {
            "&.Mui-focusVisible": { outline: focusRing, outlineOffset: -2 },
          },
        },
      },
      MuiButton: {
        defaultProps: { disableElevation: true },
        styleOverrides: {
          root: { lineHeight: 1.5, minHeight: 34 },
          sizeSmall: { fontSize: scaled(12), minHeight: 30, paddingInline: 10 },
          contained: {
            "&.Mui-focusVisible": { outlineColor: "currentColor", outlineOffset: -4 },
          },
          outlined: {
            "&:hover": { backgroundColor: alpha(colors.textPrimary, 0.04) },
          },
        },
      },
      MuiInputBase: {
        styleOverrides: {
          input: {
            "&::placeholder": { color: colors.textSecondary, opacity: 1 },
          },
        },
      },
      MuiOutlinedInput: {
        styleOverrides: {
          root: {
            "& .MuiOutlinedInput-notchedOutline": {
              borderColor: alpha(colors.textSecondary, dark ? 0.42 : 0.36),
              transition: "border-color 120ms ease",
            },
            "&:hover:where(:not(.Mui-focused, .Mui-error, .Mui-disabled)) .MuiOutlinedInput-notchedOutline":
              {
                borderColor: colors.textSecondary,
              },
          },
        },
      },
      MuiFormHelperText: {
        styleOverrides: { root: { lineHeight: 1.45, marginTop: 4 } },
      },
      MuiToggleButton: {
        styleOverrides: {
          root: {
            textTransform: "none",
            color: colors.textSecondary,
            "&.Mui-selected": {
              color: selectedText,
              backgroundColor: selected,
              fontWeight: 600,
            },
            "&.Mui-selected:hover": { backgroundColor: selectedHover },
          },
          sizeSmall: { fontSize: scaled(12), padding: "5px 10px" },
        },
      },
      MuiTab: {
        styleOverrides: {
          root: {
            fontSize: scaled(13),
            fontWeight: 500,
            letterSpacing: 0,
            minHeight: 32,
            minWidth: 0,
            padding: "6px 10px",
            textTransform: "none",
            "&.Mui-selected": { fontWeight: 600, color: selectedText },
          },
        },
      },
      MuiTabs: {
        styleOverrides: {
          root: {
            minHeight: 32,
          },
          indicator: {
            borderRadius: 999,
            height: 2,
          },
        },
      },
      MuiChip: {
        styleOverrides: {
          root: {
            borderRadius: radiusTokens.control,
            fontWeight: 500,
            letterSpacing: 0,
            fontVariantNumeric: "tabular-nums",
          },
          sizeSmall: {
            borderRadius: 6,
            fontSize: scaled(12),
            height: 23,
          },
        },
      },
      MuiIconButton: {
        styleOverrides: {
          root: {
            borderRadius: radiusTokens.control,
          },
        },
      },
      MuiTableCell: {
        styleOverrides: {
          head: {
            backgroundColor: colors.background,
            color: colors.textSecondary,
            fontSize: scaled(12),
            fontWeight: 600,
            lineHeight: 1.5,
          },
          root: { borderColor: colors.outline, fontVariantNumeric: "tabular-nums" },
        },
      },
      MuiListItemButton: {
        styleOverrides: {
          root: {
            "&.Mui-selected": {
              backgroundColor: selected,
              "& .MuiListItemText-primary": { color: selectedText, fontWeight: 600 },
            },
            "&.Mui-selected:hover": {
              backgroundColor: selectedHover,
            },
          },
        },
      },
    },
  });
}
