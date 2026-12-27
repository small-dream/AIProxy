export const colorTokens = {
  light: {
    primary: "#2563EB",
    primaryContainer: "#DBEAFE",
    secondary: "#0F766E",
    background: "#F5F7FA",
    surface: "#FFFFFF",
    surfaceVariant: "#EDF1F6",
    outline: "#DCE2EA",
    textPrimary: "#192435",
    textSecondary: "#536278",
    success: "#107342",
    warning: "#995006",
    error: "#B9363C",
    info: "#0369A1",
  },
  dark: {
    primary: "#80B4FF",
    primaryContainer: "#1E3A5F",
    secondary: "#5EEAD4",
    background: "#0F141B",
    surface: "#151B23",
    surfaceVariant: "#202A37",
    outline: "#354252",
    textPrimary: "#E8EDF5",
    textSecondary: "#ADBBCE",
    success: "#65D8A1",
    warning: "#F5BA69",
    error: "#FF8989",
    info: "#65C5F3",
  },
} as const;

export const spacingTokens = {
  xs: 4,
  sm: 8,
  md: 12,
  lg: 16,
  xl: 24,
  xxl: 32,
} as const;

export const radiusTokens = {
  control: 8,
  card: 8,
  dialog: 12,
  shell: 10,
} as const;

export type ThemeMode = keyof typeof colorTokens;
