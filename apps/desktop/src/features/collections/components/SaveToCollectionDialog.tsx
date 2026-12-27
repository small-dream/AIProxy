import {
  Button,
  CircularProgress,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  List,
  ListItemButton,
  ListItemText,
  TextField,
  Typography,
} from "@mui/material";
import { useEffect, useState } from "react";
import type { ApiCollection } from "@aiproxy/shared-types";

import {
  useCollections,
  buildCollectionTree,
  type CollectionTreeNode,
} from "@/features/collections/use-collections";
import { useI18n } from "@/i18n";

type SaveToCollectionDialogProps = {
  open: boolean;
  sessionName: string;
  /** True while the parent's save mutation is in flight (P1-24): disables
   * both buttons so a second click cannot enqueue a duplicate save. */
  saving?: boolean;
  onCancel: () => void;
  onConfirm: (collectionId: string, name?: string) => void;
};

export function SaveToCollectionDialog({
  open,
  saving = false,
  sessionName,
  onCancel,
  onConfirm,
}: SaveToCollectionDialogProps) {
  const { t } = useI18n();
  const collectionsQuery = useCollections();
  const tree = buildCollectionTree(collectionsQuery.data ?? []);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [name, setName] = useState(sessionName);

  // The dialog stays mounted; the parent toggles `open`. useState initializes
  // `name` once, so without this sync, opening the dialog for session B after
  // cancelling session A would leave the input (and the saved name) stuck on
  // A's value. Re-sync whenever the target session changes or the dialog is
  // (re)opened, so the field always reflects the current session. (M11)
  // L7: also reset the collection selection on (re)open, otherwise a selection
  // made for session A carries over when the dialog is reopened for session B
  // and the user could unknowingly save into the wrong collection.
  useEffect(() => {
    setName(sessionName);
    setSelectedId(null);
  }, [sessionName, open]);

  const allCollections = flattenTree(tree);

  return (
    <Dialog open={open} onClose={onCancel} maxWidth="xs" fullWidth>
      <DialogTitle>{t("collectionsPage.saveToCollection")}</DialogTitle>
      <DialogContent>
        <TextField
          fullWidth
          label={t("collectionsPage.requestName")}
          value={name}
          onChange={(e) => setName(e.target.value)}
          sx={{ mt: 1, mb: 2 }}
          size="small"
        />
        <Typography
          variant="caption"
          sx={{
            color: "text.secondary",
            display: "block",
            fontWeight: 600,
            mb: 1,
          }}
        >
          {t("collectionsPage.selectCollection")}
        </Typography>
        <List
          dense
          sx={{
            maxHeight: 240,
            overflow: "auto",
            border: 1,
            borderColor: "divider",
            borderRadius: 1,
            p: 0.5,
          }}
        >
          {allCollections.map((c) => (
            <ListItemButton
              key={c.id}
              selected={c.id === selectedId}
              onClick={() => setSelectedId(c.id)}
              sx={{ borderRadius: 0.75, px: 1 }}
            >
              <ListItemText
                primary={c.name}
                slotProps={{
                  primary: {
                    variant: "body2",
                    sx: {
                      fontWeight: c.id === selectedId ? 600 : 400,
                      overflowWrap: "anywhere",
                      pl: c.depth * 2,
                    },
                  },
                }}
              />
            </ListItemButton>
          ))}
          {allCollections.length === 0 && (
            <Typography
              variant="body2"
              sx={{
                color: "text.secondary",
                p: 1.5,
                textAlign: "center",
              }}
            >
              {t("collectionsPage.emptyCollections")}
            </Typography>
          )}
        </List>
      </DialogContent>
      <DialogActions>
        <Button disabled={saving} onClick={onCancel}>
          {t("common.actions.cancel")}
        </Button>
        <Button
          variant="contained"
          disabled={!selectedId || saving}
          startIcon={saving ? <CircularProgress size={16} /> : undefined}
          onClick={() => {
            if (selectedId && !saving) onConfirm(selectedId, name || undefined);
          }}
        >
          {t("collectionsPage.saveToCollection")}
        </Button>
      </DialogActions>
    </Dialog>
  );
}

function flattenTree(
  nodes: CollectionTreeNode[],
  depth = 0,
): Array<ApiCollection & { depth: number }> {
  const result: Array<ApiCollection & { depth: number }> = [];
  for (const node of nodes) {
    result.push({ ...node, depth });
    result.push(...flattenTree(node.children, depth + 1));
  }
  return result;
}
