import type { PropsWithChildren, ReactNode } from "react";
import { Card, CardContent, Stack, Typography } from "@mui/material";
import { radiusTokens } from "@aiproxy/ui-tokens";

type SectionCardProps = PropsWithChildren<{
  allowStickyFooter?: boolean;
  compact?: boolean;
  description?: string;
  leading?: ReactNode;
  title: string;
  toolbar?: ReactNode;
}>;

export function SectionCard({
  allowStickyFooter = false,
  children,
  compact = false,
  description,
  leading,
  title,
  toolbar,
}: SectionCardProps) {
  return (
    <Card
      elevation={0}
      sx={{
        border: 1,
        borderColor: "divider",
        borderRadius: `${radiusTokens.card}px`,
        height: "100%",
        overflow: allowStickyFooter ? "visible" : undefined,
      }}
    >
      <CardContent
        sx={{
          p: compact ? 2 : 2.5,
          "&:last-child": { pb: compact ? 2 : 2.5 },
        }}
      >
        <Stack
          direction="row"
          spacing={2}
          sx={{
            alignItems: "center",
            justifyContent: "space-between",
          }}
        >
          <Stack spacing={compact ? 0.25 : 0.5} sx={{ minWidth: 0 }}>
            <Stack direction="row" spacing={1} sx={{ alignItems: "center", minWidth: 0 }}>
              {leading}
              <Typography variant="h6">{title}</Typography>
            </Stack>
            {description ? (
              <Typography
                variant="body2"
                sx={{
                  color: "text.secondary",
                }}
              >
                {description}
              </Typography>
            ) : null}
          </Stack>
          {toolbar}
        </Stack>

        <Stack sx={{ mt: compact ? 1.5 : 2 }}>{children}</Stack>
      </CardContent>
    </Card>
  );
}
