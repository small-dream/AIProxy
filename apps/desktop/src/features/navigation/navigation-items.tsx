import BarChartRoundedIcon from "@mui/icons-material/BarChartRounded";
import HubOutlinedIcon from "@mui/icons-material/HubOutlined";
import VerifiedUserOutlinedIcon from "@mui/icons-material/VerifiedUserOutlined";
import EditNoteRoundedIcon from "@mui/icons-material/EditNoteRounded";
import CompareArrowsRoundedIcon from "@mui/icons-material/CompareArrowsRounded";
import FolderCopyOutlinedIcon from "@mui/icons-material/FolderCopyOutlined";
import RuleRoundedIcon from "@mui/icons-material/RuleRounded";
import SettingsOutlinedIcon from "@mui/icons-material/SettingsOutlined";
import SpeedRoundedIcon from "@mui/icons-material/SpeedRounded";
import type { ReactNode } from "react";

import type { TranslationKey } from "@/i18n";

type NavigationItem = {
  group: "manage" | "workspace";
  icon: ReactNode;
  labelKey: TranslationKey;
  to: string;
};

export const navigationItems: NavigationItem[] = [
  {
    group: "workspace",
    icon: <HubOutlinedIcon />,
    labelKey: "navigation.sessions",
    to: "/",
  },
  {
    group: "workspace",
    icon: <BarChartRoundedIcon />,
    labelKey: "navigation.insights",
    to: "/insights",
  },
  {
    group: "workspace",
    icon: <EditNoteRoundedIcon />,
    labelKey: "navigation.compose",
    to: "/compose",
  },
  {
    group: "workspace",
    icon: <FolderCopyOutlinedIcon />,
    labelKey: "navigation.collections",
    to: "/collections",
  },
  {
    group: "workspace",
    icon: <CompareArrowsRoundedIcon />,
    labelKey: "navigation.compare",
    to: "/compare",
  },
  {
    group: "workspace",
    icon: <RuleRoundedIcon />,
    labelKey: "navigation.rules",
    to: "/rules",
  },
  {
    group: "workspace",
    icon: <SpeedRoundedIcon />,
    labelKey: "navigation.throttling",
    to: "/throttling",
  },
  {
    group: "manage",
    icon: <VerifiedUserOutlinedIcon />,
    labelKey: "navigation.certificates",
    to: "/certificates",
  },
  {
    group: "manage",
    icon: <SettingsOutlinedIcon />,
    labelKey: "navigation.settings",
    to: "/settings",
  },
];
