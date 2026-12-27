import { Box, Stack, Typography } from "@mui/material";
import type { ReactNode } from "react";

export function PaneHeader({
  actions,
  icon,
  meta,
  title,
}: {
  actions?: ReactNode;
  icon: ReactNode;
  meta: string;
  title: string;
}) {
  return (
    <Stack
      direction="row"
      spacing={1}
      sx={{ alignItems: "center", flexShrink: 0, minHeight: 54, px: 1.5 }}
    >
      <Box
        sx={{
          alignItems: "center",
          bgcolor: "action.selected",
          borderRadius: 1,
          color: "primary.main",
          display: "flex",
          height: 32,
          justifyContent: "center",
          width: 32,
          "& svg": { fontSize: 18 },
        }}
      >
        {icon}
      </Box>
      <Box sx={{ flex: 1, minWidth: 0 }}>
        <Typography noWrap sx={{ fontSize: 14, fontWeight: 600 }}>
          {title}
        </Typography>
        <Typography
          noWrap
          sx={{
            color: "text.secondary",
            fontSize: 12,
            fontVariantNumeric: "tabular-nums",
          }}
        >
          {meta}
        </Typography>
      </Box>
      {actions}
    </Stack>
  );
}
