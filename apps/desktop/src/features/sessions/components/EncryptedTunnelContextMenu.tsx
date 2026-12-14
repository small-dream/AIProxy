import ContentCopyRoundedIcon from "@mui/icons-material/ContentCopyRounded";
import PlaylistAddRoundedIcon from "@mui/icons-material/PlaylistAddRounded";
import VisibilityOffRoundedIcon from "@mui/icons-material/VisibilityOffRounded";
import { Divider, ListItemIcon, ListItemText, Menu, MenuItem } from "@mui/material";
import { useTheme } from "@mui/material/styles";

import { useI18n } from "@/i18n";
import {
  buildContextMenuSlotProps,
  contextMenuItemTextProps,
  getContextMenuDividerSx,
  getContextMenuIconSx,
  getContextMenuItemSx,
} from "./context-menu.styles";

type EncryptedTunnelContextMenuProps = {
  anchorPosition: { left: number; top: number } | undefined;
  host: string | null;
  isHostIgnored: boolean;
  onAddToIncludeList: (host: string) => void;
  onClose: () => void;
  onCopyHost: (host: string) => void;
  onIgnoreHost: (host: string) => void;
  onStopIgnoringHost: (host: string) => void;
};

/**
 * Right-click actions for an Encrypted entry. Deliberately smaller than the
 * domain menu: no capture/export actions exist for a tunnel whose plaintext is
 * never available.
 */
export function EncryptedTunnelContextMenu({
  anchorPosition,
  host,
  isHostIgnored,
  onAddToIncludeList,
  onClose,
  onCopyHost,
  onIgnoreHost,
  onStopIgnoringHost,
}: EncryptedTunnelContextMenuProps) {
  const { t } = useI18n();
  const theme = useTheme();

  if (!host) {
    return null;
  }

  const menuItemSx = getContextMenuItemSx(theme);
  const dividerSx = getContextMenuDividerSx(theme);
  const iconSx = getContextMenuIconSx(theme);

  return (
    <Menu
      anchorPosition={anchorPosition ?? { left: 0, top: 0 }}
      anchorReference="anchorPosition"
      onClose={onClose}
      open={anchorPosition !== undefined}
      slotProps={buildContextMenuSlotProps(180)}
    >
      <MenuItem
        onClick={() => {
          onAddToIncludeList(host);
          onClose();
        }}
        sx={menuItemSx}
      >
        <ListItemIcon sx={iconSx}>
          <PlaylistAddRoundedIcon fontSize="small" />
        </ListItemIcon>
        <ListItemText {...contextMenuItemTextProps}>
          {t("contextMenu.addToIncludeList")}
        </ListItemText>
      </MenuItem>

      <MenuItem
        onClick={() => {
          onCopyHost(host);
          onClose();
        }}
        sx={menuItemSx}
      >
        <ListItemIcon sx={iconSx}>
          <ContentCopyRoundedIcon fontSize="small" />
        </ListItemIcon>
        <ListItemText {...contextMenuItemTextProps}>{t("contextMenu.copyHost")}</ListItemText>
      </MenuItem>

      <Divider sx={dividerSx} />

      {isHostIgnored ? (
        <MenuItem
          onClick={() => {
            onStopIgnoringHost(host);
            onClose();
          }}
          sx={menuItemSx}
        >
          <ListItemIcon sx={iconSx}>
            <VisibilityOffRoundedIcon fontSize="small" />
          </ListItemIcon>
          <ListItemText {...contextMenuItemTextProps}>
            {t("contextMenu.stopIgnoringHost")}
          </ListItemText>
        </MenuItem>
      ) : (
        <MenuItem
          onClick={() => {
            onIgnoreHost(host);
            onClose();
          }}
          sx={menuItemSx}
        >
          <ListItemIcon sx={iconSx}>
            <VisibilityOffRoundedIcon fontSize="small" />
          </ListItemIcon>
          <ListItemText {...contextMenuItemTextProps}>{t("contextMenu.ignoreHost")}</ListItemText>
        </MenuItem>
      )}
    </Menu>
  );
}
