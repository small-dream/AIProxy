import type { DragEndEvent, DragOverEvent, DragStartEvent } from "@dnd-kit/core";
import { DndContext, pointerWithin } from "@dnd-kit/core";
import AccountTreeRoundedIcon from "@mui/icons-material/AccountTreeRounded";
import CreateNewFolderRoundedIcon from "@mui/icons-material/CreateNewFolderRounded";
import FolderRoundedIcon from "@mui/icons-material/FolderRounded";
import { Box, Divider, IconButton, Tooltip } from "@mui/material";
import type React from "react";

import type { ApiCollectionItem, ApiEnvironment } from "@aiproxy/shared-types";

import { CollectionTreeNodeView } from "@/features/collections/components/CollectionTreeNodeView";
import { EmptyPaneState, LoadingState } from "@/features/collections/components/PaneStates";
import { PaneHeader } from "@/features/collections/components/PaneHeader";
import { SearchInput } from "@/features/collections/components/SearchInput";
import { WorkbenchPane } from "@/features/collections/components/WorkbenchPane";
import type {
  CollectionEditorItem,
  RenameTarget,
} from "@/features/collections/components/tree-types";
import type { CollectionTreeNode } from "@/features/collections/use-collections";
import type { DropPosition } from "@/features/collections/components/dnd-helpers";
import { EnvironmentSelector } from "@/features/environments/components/EnvironmentSelector";
import type { TranslationKey, TranslationParams } from "@/i18n";

export interface CollectionTreePaneProps {
  // Data
  filteredTree: CollectionTreeNode[];
  collectionCount: number;
  items: ApiCollectionItem[];
  isCollectionsLoading: boolean;
  isItemsLoading: boolean;

  // Selection
  selectedCollectionId: string | null;
  selectedItemId: string | null;
  collectionFilter: string;

  // DnD
  dndSensors: ReturnType<typeof import("@dnd-kit/core").useSensors>;
  dropTarget: { overDndId: string; position: DropPosition } | null;

  // Tree state
  isFolderExpanded: (id: string) => boolean;

  // Environment
  activeEnvironmentId: string | null;
  environments: ApiEnvironment[];
  hasEnvError: boolean;

  // Callbacks
  onCollectionFilterChange: (filter: string) => void;
  onSelectCollection: (id: string) => void;
  onSelectItem: (item: CollectionEditorItem) => void;
  onNewCollection: () => void;
  onAddChildFolder: (parentId: string) => void;
  onDeleteCollection: (id: string) => void;
  onDeleteItem: (item: CollectionEditorItem) => void;
  onNewRequest: (collectionId?: string | null) => void;
  onToggleExpand: (id: string, expanded: boolean) => void;
  onContextMenu: (event: React.MouseEvent, target: RenameTarget) => void;
  onDragStart: (event: DragStartEvent) => void;
  onDragOver: (event: DragOverEvent) => void;
  onDragEnd: (event: DragEndEvent) => void;
  onDragCancel: () => void;
  onEnvironmentChange: (id: string | null) => void;
  onManageEnvironments: () => void;

  // i18n
  t: (key: TranslationKey, params?: TranslationParams) => string;
}

export function CollectionTreePane({
  filteredTree,
  collectionCount,
  items,
  isCollectionsLoading,
  isItemsLoading,
  selectedCollectionId,
  selectedItemId,
  collectionFilter,
  dndSensors,
  dropTarget,
  isFolderExpanded,
  activeEnvironmentId,
  environments,
  hasEnvError,
  onCollectionFilterChange,
  onSelectCollection,
  onSelectItem,
  onNewCollection,
  onAddChildFolder,
  onDeleteCollection,
  onDeleteItem,
  onNewRequest,
  onToggleExpand,
  onContextMenu,
  onDragStart,
  onDragOver,
  onDragEnd,
  onDragCancel,
  onEnvironmentChange,
  onManageEnvironments,
  t,
}: CollectionTreePaneProps) {
  return (
    <WorkbenchPane
      sx={{
        borderRight: 0,
        borderBottomRightRadius: 0,
        borderTopRightRadius: 0,
      }}
    >
      <PaneHeader
        icon={<AccountTreeRoundedIcon />}
        meta={t("collectionsPage.collectionCount", { count: collectionCount })}
        title={t("collectionsPage.library")}
        actions={
          <Tooltip title={t("collectionsPage.newCollection")}>
            <IconButton size="small" onClick={onNewCollection}>
              <CreateNewFolderRoundedIcon fontSize="small" />
            </IconButton>
          </Tooltip>
        }
      />
      <Box sx={{ px: 1.5, pb: 1.5 }}>
        <SearchInput
          onChange={onCollectionFilterChange}
          placeholder={t("collectionsPage.searchCollections")}
          value={collectionFilter}
        />
      </Box>
      <Divider />

      <Box
        sx={{
          flex: "1 1 0",
          minHeight: 0,
          overflow: "auto",
          py: 0.75,
          "& :is(.collection-row, .collection-item-row)": {
            "&:focus-visible": {
              outline: "2px solid",
              outlineColor: "primary.main",
              outlineOffset: -2,
            },
            "& > .MuiIconButton-root": { p: 0.5, opacity: 0 },
            "&:is(:hover, :focus-within) > .MuiIconButton-root": { opacity: 1 },
          },
        }}
      >
        {isCollectionsLoading ? (
          <LoadingState />
        ) : filteredTree.length > 0 ? (
          <DndContext
            collisionDetection={pointerWithin}
            sensors={dndSensors}
            onDragStart={onDragStart}
            onDragOver={onDragOver}
            onDragEnd={onDragEnd}
            onDragCancel={onDragCancel}
          >
            {filteredTree.map((node) => (
              <CollectionTreeNodeView
                key={node.id}
                depth={0}
                deleteItemLabel={t("collectionsPage.deleteItem")}
                isFolderExpanded={isFolderExpanded}
                isItemsLoading={isItemsLoading}
                node={node}
                onAddChild={onAddChildFolder}
                onContextMenu={onContextMenu}
                onDelete={onDeleteCollection}
                onDeleteItem={onDeleteItem}
                onNewRequest={onNewRequest}
                onSelect={onSelectCollection}
                onSelectItem={onSelectItem}
                onToggleExpand={onToggleExpand}
                overId={dropTarget?.overDndId ?? null}
                overPosition={dropTarget?.position ?? null}
                selectedCollectionItems={items}
                selectedCollectionId={selectedCollectionId}
                selectedItemId={selectedItemId}
                t={t}
              />
            ))}
          </DndContext>
        ) : (
          <EmptyPaneState
            actionLabel={t("collectionsPage.newCollection")}
            icon={<FolderRoundedIcon />}
            onAction={onNewCollection}
            title={t("collectionsPage.emptyCollections")}
          />
        )}
      </Box>

      <Divider />
      <Box sx={{ p: 1.5 }}>
        <EnvironmentSelector
          activeEnvironmentId={activeEnvironmentId}
          environments={environments}
          hasEnvError={hasEnvError}
          onEnvironmentChange={onEnvironmentChange}
          onManageEnvironments={onManageEnvironments}
        />
      </Box>
    </WorkbenchPane>
  );
}
