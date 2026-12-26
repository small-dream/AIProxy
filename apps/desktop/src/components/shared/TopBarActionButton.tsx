import { IconButton, Tooltip } from "@mui/material";
import { alpha } from "@mui/material/styles";
import type { ReactNode } from "react";

type TopBarActionTone = "default" | "error" | "primary" | "success";
type TopBarActionVariant = "filled" | "outlined";
type TopBarActionSize = "small" | "medium";

type TopBarActionButtonProps = {
  ariaPressed?: boolean;
  buttonRef?: React.RefObject<HTMLButtonElement | null>;
  disabled?: boolean;
  icon: ReactNode;
  label: string;
  onClick: () => void;
  /** "medium" is reserved for the primary proxy start/stop action. */
  size?: TopBarActionSize;
  tone?: TopBarActionTone;
  variant?: TopBarActionVariant;
};

export function TopBarActionButton({
  ariaPressed,
  buttonRef,
  disabled = false,
  icon,
  label,
  onClick,
  size = "small",
  tone = "default",
  variant = "outlined",
}: TopBarActionButtonProps) {
  return (
    <Tooltip arrow title={label}>
      <span style={{ display: "inline-flex" }}>
        <IconButton
          ref={buttonRef}
          aria-label={label}
          aria-pressed={ariaPressed}
          disabled={disabled}
          onClick={onClick}
          size="small"
          sx={(theme) => {
            const dimension = size === "medium" ? 40 : 32;
            const iconFontSize = size === "medium" ? 22 : 18;
            const filled = variant === "filled";
            const primaryAction = filled && size === "medium" && tone !== "default";
            const accent =
              tone === "default" ? theme.palette.text.primary : theme.palette[tone].main;
            const dark = theme.palette.mode === "dark";

            return {
              bgcolor: primaryAction
                ? accent
                : filled
                  ? alpha(accent, dark ? 0.16 : 0.09)
                  : undefined,
              borderRadius: size === "medium" ? "50%" : 1,
              color: primaryAction
                ? theme.palette[tone].contrastText
                : filled
                  ? accent
                  : theme.palette.text.secondary,
              height: dimension,
              width: dimension,
              "& .MuiSvgIcon-root": { fontSize: iconFontSize },
              "&:hover": {
                bgcolor: primaryAction
                  ? theme.palette[tone][dark ? "light" : "dark"]
                  : alpha(accent, filled ? 0.2 : 0.08),
                color: filled ? undefined : theme.palette.text.primary,
              },
              "&.Mui-focusVisible": primaryAction
                ? { outlineColor: theme.palette[tone].contrastText, outlineOffset: -4 }
                : undefined,
              "&.Mui-disabled": {
                bgcolor: filled ? "action.disabledBackground" : "transparent",
                color: "action.disabled",
              },
            };
          }}
        >
          {icon}
        </IconButton>
      </span>
    </Tooltip>
  );
}
