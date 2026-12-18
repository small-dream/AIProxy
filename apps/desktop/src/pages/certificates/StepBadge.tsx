import { Box } from "@mui/material";
import { alpha } from "@mui/material/styles";

export function StepBadge({ step }: { step: number }) {
  return (
    <Box
      aria-hidden
      sx={(theme) => ({
        alignItems: "center",
        bgcolor: alpha(theme.palette.primary.main, theme.palette.mode === "dark" ? 0.2 : 0.1),
        border: "1px solid",
        borderColor: alpha(theme.palette.primary.main, theme.palette.mode === "dark" ? 0.45 : 0.3),
        borderRadius: "50%",
        color: "primary.main",
        display: "inline-flex",
        flexShrink: 0,
        fontSize: 12,
        fontWeight: 700,
        height: 24,
        justifyContent: "center",
        lineHeight: 1,
        width: 24,
      })}
    >
      {step}
    </Box>
  );
}
