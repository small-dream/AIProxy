import { Box } from "@mui/material";

export function StepBadge({ step }: { step: number }) {
  return (
    <Box
      aria-hidden
      sx={{
        alignItems: "center",
        bgcolor: "action.selected",
        borderRadius: "50%",
        color: "var(--aiproxy-selected-text)",
        display: "inline-flex",
        flexShrink: 0,
        fontSize: 12,
        fontWeight: 600,
        height: 24,
        justifyContent: "center",
        lineHeight: 1,
        width: 24,
      }}
    >
      {step}
    </Box>
  );
}
