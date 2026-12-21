import type { SessionSummary } from "@aiproxy/shared-types";

import { enMessages } from "@/i18n/messages/en";
import { isClientCancelledStatus } from "./components/session-inspector.helpers";
import type { SessionListOptions } from "./session-containers.helpers";
import { isWebSocketSessionProtocol } from "./session-protocol.helpers";

export type SessionExplorerResourceKind =
  | "api"
  | "cancelled"
  | "connectionFailed"
  | "css"
  | "file"
  | "html"
  | "image"
  | "javascript"
  | "pending"
  | "request"
  | "text"
  | "warning"
  | "websocket";

export type SessionPathLeaf = {
  kind: "leaf";
  pinned?: boolean;
  marked?: boolean;
  searchText: string;
  segmentLabel: string;
  session: SessionSummary;
};

export type SessionPathBranch = {
  branchType: "host" | "path";
  children: SessionPathNode[];
  host?: string;
  kind: "branch";
  pathKey: string;
  searchText: string;
  segmentLabel: string;
};

export type SessionPathNode = SessionPathLeaf | SessionPathBranch;

export type SessionHostGroup = {
  host: string | null;
  isFocused: boolean;
  key: string;
  kind: "aggregate" | "host";
  label: string;
  latestStartedAt: string;
  searchText: string;
  sessions: SessionSummary[];
  totalCount: number;
  tree: SessionPathNode[];
};

type BuildSessionHostGroupsOptions = {
  focusedHosts?: Iterable<string>;
  listOptions?: SessionListOptions | undefined;
  unfocusedLabel?: string;
};

type MutablePathBranch = {
  children: Map<string, MutablePathBranch>;
  leaves: SessionSummary[];
  pathKey: string;
  segmentLabel: string;
};

export function buildSessionHostGroups(
  sessions: SessionSummary[],
  keyword: string,
  options: BuildSessionHostGroupsOptions & { unknownHostLabel?: string } = {},
): SessionHostGroup[] {
  const groupsByHost = new Map<string, SessionSummary[]>();

  for (const session of sessions) {
    if (!matchesKeyword(session, keyword)) {
      continue;
    }

    const host = normalizeHost(session.host, options.unknownHostLabel);
    const existingGroup = groupsByHost.get(host) ?? [];

    existingGroup.push(session);
    groupsByHost.set(host, existingGroup);
  }

  const normalizedFocusedHosts = normalizeOptionalHosts(options.focusedHosts);
  const hostGroups = Array.from(groupsByHost.entries()).map(([host, groupedSessions]) =>
    createHostGroup(host, groupedSessions, normalizedFocusedHosts.has(host), options.listOptions),
  );

  if (normalizedFocusedHosts.size === 0) {
    return hostGroups;
  }

  const focusedGroups = hostGroups.filter(
    (group) => group.host !== null && normalizedFocusedHosts.has(group.host),
  );

  if (focusedGroups.length === 0) {
    return hostGroups;
  }

  const unfocusedGroups = hostGroups.filter(
    (group) => group.host === null || !normalizedFocusedHosts.has(group.host),
  );

  if (unfocusedGroups.length === 0) {
    return focusedGroups;
  }

  return [
    ...focusedGroups,
    createAggregateGroup(unfocusedGroups, options.unfocusedLabel ?? "Unfocused"),
  ];
}

export function resolveSessionHostUrl(
  sessions: readonly SessionSummary[],
  host: string | null | undefined,
): string | null {
  const normalizedHost = host?.trim() ?? "";

  if (!normalizedHost) {
    return null;
  }

  let latestSession: SessionSummary | undefined;

  for (const session of sessions) {
    if (session.host === normalizedHost) {
      latestSession = session;
    }
  }

  if (!latestSession) {
    return normalizedHost;
  }

  try {
    return new URL(latestSession.url).origin || normalizedHost;
  } catch {
    return normalizedHost;
  }
}

export function reconcileExpandedKeys(
  expandedKeys: string[],
  groups: SessionHostGroup[],
  additionalKeys: Iterable<string> = [],
): string[] {
  const availableKeys = new Set<string>();
  const expansionAliases = new Map<string, string[]>();

  for (const key of additionalKeys) {
    availableKeys.add(key);
  }

  for (const group of groups) {
    availableKeys.add(group.key);
    collectBranchKeys(group.tree, group.key, availableKeys);
    collectExpansionAliases(group, expansionAliases);
  }

  const reconciledKeys: string[] = [];
  const seenKeys = new Set<string>();

  for (const key of expandedKeys) {
    appendExpandedKey(key, availableKeys, reconciledKeys, seenKeys);

    const aliases = expansionAliases.get(key) ?? [];

    for (const alias of aliases) {
      appendExpandedKey(alias, availableKeys, reconciledKeys, seenKeys);
    }
  }

  return reconciledKeys;
}

/**
 * Session ids in the exact visual order of the explorer tree: host groups in
 * list order, then their path-branch leaves depth-first, skipping collapsed
 * hosts and branches. This is the single source of truth for both keyboard
 * navigation and Shift+click range selection so both follow what the user
 * actually sees (capture order and tree order differ once paths are grouped).
 */
export function collectVisibleSessionIds(
  groups: SessionHostGroup[],
  expandedKeys: Iterable<string>,
): string[] {
  const expanded = new Set(expandedKeys);
  const ids: string[] = [];

  const appendNode = (groupKey: string, node: SessionPathNode) => {
    if (node.kind === "leaf") {
      ids.push(node.session.id);
      return;
    }

    if (expanded.has(`${groupKey}::${node.pathKey}`)) {
      for (const child of node.children) {
        appendNode(groupKey, child);
      }
    }
  };

  for (const group of groups) {
    if (!expanded.has(group.key)) {
      continue;
    }
    for (const node of group.tree) {
      appendNode(group.key, node);
    }
  }

  return ids;
}

export type SessionExplorerKeyboardDirection = "down" | "end" | "home" | "up";

export type SessionExplorerKeyboardExpandableKind = "branch" | "encrypted-group" | "host";

type SessionExplorerKeyboardEntryBase = {
  /** ARIA tree level (1 = host / Encrypted group row). */
  level: number;
  /** Flattened index in the renderer's visible rows. */
  rowIndex: number;
  /** Stable identity for active-row tracking across expand/collapse relayouts. */
  rowKey: string;
};

export type SessionExplorerKeyboardExpandableEntry = SessionExplorerKeyboardEntryBase & {
  expandKey: string;
  expanded: boolean;
  kind: SessionExplorerKeyboardExpandableKind;
};

export type SessionExplorerKeyboardLeafEntry = SessionExplorerKeyboardEntryBase & {
  kind: "leaf";
  sessionId: string;
};

export type SessionExplorerKeyboardTunnelEntry = SessionExplorerKeyboardEntryBase & {
  kind: "encrypted-tunnel";
  tunnelKey: string;
};

/**
 * A keyboard-traversable explorer row paired with its index in the flattened
 * `visibleRows` list rendered by the virtualizer. Expandable rows (hosts,
 * branches, Encrypted groups) are part of the tree keyboard traversal too, so
 * keyboard users can expand/collapse them without a pointer. Keeping the row
 * index here lets navigation scroll to the exact virtual row instead of looking
 * it up in the DOM (off-screen rows are not mounted).
 */
export type SessionExplorerKeyboardEntry =
  | SessionExplorerKeyboardExpandableEntry
  | SessionExplorerKeyboardLeafEntry
  | SessionExplorerKeyboardTunnelEntry;

export type SessionExplorerKeyboardSelection = {
  encryptedTunnelKey?: string | undefined;
  sessionId?: string | undefined;
};

export function findSessionExplorerKeyboardEntry(
  entries: readonly SessionExplorerKeyboardEntry[],
  selection: SessionExplorerKeyboardSelection,
): SessionExplorerKeyboardEntry | undefined {
  return entries.find((entry) => {
    if (entry.kind === "leaf") {
      return entry.sessionId === selection.sessionId;
    }

    if (entry.kind === "encrypted-tunnel") {
      return entry.tunnelKey === selection.encryptedTunnelKey;
    }

    return false;
  });
}

export function resolveSessionExplorerKeyboardEntry(
  entries: readonly SessionExplorerKeyboardEntry[],
  currentIndex: number,
  direction: SessionExplorerKeyboardDirection,
): SessionExplorerKeyboardEntry | undefined {
  if (entries.length === 0) {
    return undefined;
  }

  let nextIndex: number;

  if (direction === "home") {
    nextIndex = 0;
  } else if (direction === "end") {
    nextIndex = entries.length - 1;
  } else if (currentIndex === -1) {
    nextIndex = 0;
  } else if (direction === "down") {
    nextIndex = Math.min(currentIndex + 1, entries.length - 1);
  } else {
    nextIndex = Math.max(currentIndex - 1, 0);
  }

  return entries[nextIndex];
}

/**
 * Parent row for ArrowLeft: nearest preceding row with a smaller tree level.
 * Works for leaves (parent branch/host), encrypted tunnels (Encrypted group)
 * and collapsed branches (parent host/path branch).
 */
export function getSessionExplorerParentEntry(
  entries: readonly SessionExplorerKeyboardEntry[],
  currentIndex: number,
): SessionExplorerKeyboardEntry | undefined {
  const current = entries[currentIndex];
  if (!current) {
    return undefined;
  }

  for (let index = currentIndex - 1; index >= 0; index -= 1) {
    const candidate = entries[index];
    if (candidate && candidate.level < current.level) {
      return candidate;
    }
  }

  return undefined;
}

/**
 * First child row for ArrowRight on an expanded row: the immediately following
 * entry when it is one tree level deeper.
 */
export function getSessionExplorerFirstChildEntry(
  entries: readonly SessionExplorerKeyboardEntry[],
  currentIndex: number,
): SessionExplorerKeyboardEntry | undefined {
  const current = entries[currentIndex];
  const next = entries[currentIndex + 1];
  if (!current || !next || next.level <= current.level) {
    return undefined;
  }

  return next;
}

/**
 * Every session under a tree node, in tree order. Used by the folder context
 * menu so "save all files here" covers the whole subtree, not just the node's
 * direct children.
 */
export function collectBranchSessions(node: SessionPathNode): SessionSummary[] {
  if (node.kind === "leaf") {
    return [node.session];
  }

  const sessions: SessionSummary[] = [];

  for (const child of node.children) {
    sessions.push(...collectBranchSessions(child));
  }

  return sessions;
}

export function getSessionLeafLabel(session: SessionSummary): string {
  const { pathname } = splitSessionPath(session.path);
  const segments = pathnameSegments(pathname);
  const lastSegment = segments.at(-1);

  if (!lastSegment || lastSegment.length === 0) {
    return "/";
  }

  return lastSegment;
}

export function getSessionQuerySuffix(session: SessionSummary): string {
  return splitSessionPath(session.path).search;
}

export function getSessionResourceKind(session: SessionSummary): SessionExplorerResourceKind {
  if (session.failure && session.statusCode <= 0) {
    return "connectionFailed";
  }

  if (session.statusCode <= 0) {
    return "pending";
  }

  if (isClientCancelledStatus(session.statusCode)) {
    return "cancelled";
  }

  if (session.statusCode >= 400) {
    return "warning";
  }

  if (session.statusCode === 101 || isWebSocketSessionProtocol(session)) {
    return "websocket";
  }

  const mimeType = session.responseMimeType?.toLowerCase() ?? "";
  const leafLabel = getSessionLeafLabel(session).toLowerCase();

  if (mimeType.includes("json") || leafLabel.endsWith(".json")) {
    return "api";
  }

  if (
    mimeType.includes("javascript") ||
    mimeType.includes("ecmascript") ||
    leafLabel.endsWith(".js") ||
    leafLabel.endsWith(".mjs") ||
    leafLabel.endsWith(".cjs")
  ) {
    return "javascript";
  }

  if (mimeType.includes("css") || leafLabel.endsWith(".css")) {
    return "css";
  }

  if (mimeType.includes("html") || leafLabel.endsWith(".html") || leafLabel.endsWith(".htm")) {
    return "html";
  }

  if (
    mimeType.startsWith("image/") ||
    /(\.png|\.jpg|\.jpeg|\.gif|\.webp|\.svg|\.ico|\.bmp|\.avif)$/.test(leafLabel)
  ) {
    return "image";
  }

  if (
    mimeType.startsWith("text/") ||
    mimeType.includes("xml") ||
    mimeType.includes("plain") ||
    leafLabel.endsWith(".txt") ||
    leafLabel.endsWith(".xml")
  ) {
    return "text";
  }

  if (pathnameLooksLikeDirectory(session.path)) {
    return "request";
  }

  return "file";
}

function collectBranchKeys(
  nodes: SessionPathNode[],
  parentKey: string,
  availableKeys: Set<string>,
) {
  for (const node of nodes) {
    if (node.kind !== "branch") {
      continue;
    }

    const key = `${parentKey}::${node.pathKey}`;
    availableKeys.add(key);
    collectBranchKeys(node.children, parentKey, availableKeys);
  }
}

function appendExpandedKey(
  key: string,
  availableKeys: Set<string>,
  reconciledKeys: string[],
  seenKeys: Set<string>,
) {
  if (!availableKeys.has(key) || seenKeys.has(key)) {
    return;
  }

  seenKeys.add(key);
  reconciledKeys.push(key);
}

function collectExpansionAliases(group: SessionHostGroup, aliases: Map<string, string[]>) {
  if (group.kind === "aggregate") {
    collectAggregateExpansionAliases(group, aliases);
    return;
  }

  collectStandaloneHostExpansionAliases(group, aliases);
}

function collectAggregateExpansionAliases(group: SessionHostGroup, aliases: Map<string, string[]>) {
  for (const node of group.tree) {
    if (node.kind !== "branch" || node.branchType !== "host" || !node.host) {
      continue;
    }

    const aggregateHostKey = `${group.key}::${node.pathKey}`;

    addExpansionAlias(aliases, node.host, [group.key, aggregateHostKey]);
    collectAggregateBranchExpansionAliases({
      aggregateGroupKey: group.key,
      aggregateHostKey,
      aliases,
      host: node.host,
      hostPathPrefix: node.pathKey,
      nodes: node.children,
    });
  }
}

function collectAggregateBranchExpansionAliases({
  aggregateGroupKey,
  aggregateHostKey,
  aliases,
  host,
  hostPathPrefix,
  nodes,
}: {
  aggregateGroupKey: string;
  aggregateHostKey: string;
  aliases: Map<string, string[]>;
  host: string;
  hostPathPrefix: string;
  nodes: SessionPathNode[];
}) {
  for (const node of nodes) {
    if (node.kind !== "branch") {
      continue;
    }

    const legacyPathKey = node.pathKey.startsWith(`${hostPathPrefix}/`)
      ? node.pathKey.slice(hostPathPrefix.length + 1)
      : node.pathKey;
    const aggregateBranchKey = `${aggregateGroupKey}::${node.pathKey}`;

    addExpansionAlias(aliases, `${host}::${legacyPathKey}`, [
      aggregateGroupKey,
      aggregateHostKey,
      aggregateBranchKey,
    ]);
    collectAggregateBranchExpansionAliases({
      aggregateGroupKey,
      aggregateHostKey,
      aliases,
      host,
      hostPathPrefix,
      nodes: node.children,
    });
  }
}

function collectStandaloneHostExpansionAliases(
  group: SessionHostGroup,
  aliases: Map<string, string[]>,
) {
  if (!group.host) {
    return;
  }

  const aggregateHostPathKey = `host:${group.host}`;

  addExpansionAlias(aliases, `__unfocused__::${aggregateHostPathKey}`, [group.key]);
  collectStandaloneBranchExpansionAliases(group.tree, group.host, aggregateHostPathKey, aliases);
}

function collectStandaloneBranchExpansionAliases(
  nodes: SessionPathNode[],
  host: string,
  aggregateHostPathKey: string,
  aliases: Map<string, string[]>,
) {
  for (const node of nodes) {
    if (node.kind !== "branch") {
      continue;
    }

    addExpansionAlias(aliases, `__unfocused__::${aggregateHostPathKey}/${node.pathKey}`, [
      host,
      `${host}::${node.pathKey}`,
    ]);
    collectStandaloneBranchExpansionAliases(node.children, host, aggregateHostPathKey, aliases);
  }
}

function addExpansionAlias(aliases: Map<string, string[]>, key: string, aliasKeys: string[]) {
  const existingAliases = aliases.get(key) ?? [];
  aliases.set(key, [...existingAliases, ...aliasKeys]);
}

export function matchesKeyword(session: SessionSummary, keyword: string): boolean {
  const normalizedKeyword = keyword.trim().toLowerCase();

  if (normalizedKeyword.length === 0) {
    return true;
  }

  const haystacks = [
    session.host,
    session.path,
    session.url,
    session.method,
    String(session.statusCode),
    session.responseMimeType ?? "",
    session.httpVersion ?? "",
    session.transportProtocol ?? "",
    session.applicationProtocol ?? "",
  ];

  return haystacks.some((value) => value.toLowerCase().includes(normalizedKeyword));
}

function normalizeHost(host: string, unknownHostLabel?: string): string {
  const normalizedHost = host.trim();

  return normalizedHost.length > 0
    ? normalizedHost
    : (unknownHostLabel ?? enMessages.sessionExplorer.unknownHost);
}

function normalizeOptionalHost(host?: string | null): string | null {
  if (!host) {
    return null;
  }

  const normalizedHost = host.trim();

  return normalizedHost.length > 0 ? normalizedHost : null;
}

function normalizeOptionalHosts(hosts?: Iterable<string>): Set<string> {
  if (!hosts) {
    return new Set();
  }

  const normalizedHosts = new Set<string>();

  for (const host of hosts) {
    const normalizedHost = normalizeOptionalHost(host);

    if (normalizedHost) {
      normalizedHosts.add(normalizedHost);
    }
  }

  return normalizedHosts;
}

function createHostGroup(
  host: string,
  groupedSessions: SessionSummary[],
  isFocused: boolean,
  options?: SessionListOptions,
): SessionHostGroup {
  const orderedSessions = [...groupedSessions];

  return {
    host,
    isFocused,
    key: host,
    kind: "host",
    label: host,
    latestStartedAt: orderedSessions.at(-1)?.startedAt ?? "",
    searchText: buildSearchText(host),
    sessions: orderedSessions,
    totalCount: orderedSessions.length,
    tree: buildPathTree(orderedSessions, options),
  };
}

function createAggregateGroup(groups: SessionHostGroup[], label: string): SessionHostGroup {
  const sessions = groups.flatMap((group) => group.sessions);

  return {
    host: null,
    isFocused: false,
    key: "__unfocused__",
    kind: "aggregate",
    label,
    latestStartedAt: sessions.at(-1)?.startedAt ?? "",
    searchText: buildSearchText(label, ...groups.map((group) => group.label)),
    sessions,
    totalCount: sessions.length,
    tree: buildAggregateTree(groups),
  };
}

function buildPathTree(
  sessions: SessionSummary[],
  options?: SessionListOptions,
): SessionPathNode[] {
  const root: MutablePathBranch = {
    children: new Map<string, MutablePathBranch>(),
    leaves: [],
    pathKey: "",
    segmentLabel: "",
  };

  for (const session of sessions) {
    const { pathname, search } = splitSessionPath(session.path);
    const segments = pathnameSegments(pathname);

    if (shouldGroupDirectoryQueryAtPathLevel(segments, pathname, search)) {
      const segment = segments[0]!;
      const existingChild = root.children.get(segment);

      if (existingChild) {
        existingChild.leaves.push(session);
        continue;
      }

      root.children.set(segment, {
        children: new Map<string, MutablePathBranch>(),
        leaves: [session],
        pathKey: segment,
        segmentLabel: segment,
      });
      continue;
    }

    if (segments.length <= 1) {
      root.leaves.push(session);
      continue;
    }

    let currentNode = root;

    segments.slice(0, -1).forEach((segment, index) => {
      const pathKey = segments.slice(0, index + 1).join("/");
      const existingChild = currentNode.children.get(segment);

      if (existingChild) {
        currentNode = existingChild;
        return;
      }

      const childNode: MutablePathBranch = {
        children: new Map<string, MutablePathBranch>(),
        leaves: [],
        pathKey,
        segmentLabel: segment,
      };

      currentNode.children.set(segment, childNode);
      currentNode = childNode;
    });

    currentNode.leaves.push(session);
  }

  return materializePathNodes(root, options);
}

/** Compare UTC milliseconds separately from the RFC 3339 sub-millisecond
 * fraction. Combining nanoseconds with the Unix epoch would lose precision. */
function startTimeParts(value: string) {
  // WebViews differ when Date.parse sees more or fewer than three digits.
  // Normalize the millisecond part and compare the next six digits separately.
  const parts = /^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})\.(\d+)(Z|[+-]\d{2}:\d{2})$/i.exec(value);
  if (!parts) return { milliseconds: Date.parse(value) || 0, nanoseconds: 0 };
  const fraction = parts[2]!.slice(0, 9).padEnd(9, "0");
  const milliseconds = `${parts[1]}.${fraction.slice(0, 3)}${parts[3]}`.toUpperCase();
  return {
    milliseconds: Date.parse(milliseconds) || 0,
    nanoseconds: Number(fraction.slice(3)),
  };
}

function materializePathNodes(
  branch: MutablePathBranch,
  options?: SessionListOptions,
): SessionPathNode[] {
  const nodes: SessionPathNode[] = [];
  const branchEntries = Array.from(branch.children.entries());

  branchEntries.forEach(([, childBranch]) => {
    const childNodes = materializePathNodes(childBranch, options);

    nodes.push({
      branchType: "path",
      children: childNodes,
      kind: "branch",
      pathKey: childBranch.pathKey,
      searchText: buildSearchText(childBranch.segmentLabel),
      segmentLabel: childBranch.segmentLabel,
    });
  });

  // Sort sibling requests only. Leave folder order and the capture-order
  // session array (used by exports and comparisons) untouched. Stable ties
  // preserve capture order, including ties between multiple pinned requests.
  if (
    options &&
    branch.leaves.length > 1 &&
    (options.sort !== "capture" || options.pinnedIds.size > 0)
  ) {
    const times = new Map<string, ReturnType<typeof startTimeParts>>();
    if (options.sort === "newest") {
      for (const session of branch.leaves) times.set(session.id, startTimeParts(session.startedAt));
    }
    branch.leaves.sort((left, right) => {
      const pin = Number(options.pinnedIds.has(right.id)) - Number(options.pinnedIds.has(left.id));
      if (pin) return pin;
      switch (options.sort) {
        case "newest": {
          const a = times.get(left.id)!;
          const b = times.get(right.id)!;
          return b.milliseconds - a.milliseconds || b.nanoseconds - a.nanoseconds;
        }
        case "duration":
          return right.durationMs - left.durationMs;
        case "size":
          return right.sizeBytes - left.sizeBytes;
        case "capture":
          return 0;
      }
    });
  }
  const rootLeaves = branch.leaves.map((session) => ({
    kind: "leaf" as const,
    ...(options?.pinnedIds.has(session.id) ? { pinned: true } : {}),
    ...(options?.markedIds.has(session.id) ? { marked: true } : {}),
    searchText: buildSearchText(
      session.host,
      session.path,
      session.url,
      session.method,
      session.responseMimeType ?? "",
    ),
    segmentLabel: getSessionTreeLeafLabel(session),
    session,
  }));

  return [...nodes, ...rootLeaves];
}

function buildSearchText(...parts: string[]): string {
  return parts.join(" ").trim().toLowerCase();
}

function buildAggregateTree(groups: SessionHostGroup[]): SessionPathNode[] {
  return groups.map((group) => {
    const branchPathKey = `host:${group.label}`;

    return {
      branchType: "host" as const,
      children: prefixBranchPathKeys(group.tree, branchPathKey),
      host: group.host ?? group.label,
      kind: "branch" as const,
      pathKey: branchPathKey,
      searchText: buildSearchText(group.label),
      segmentLabel: group.label,
    };
  });
}

function prefixBranchPathKeys(nodes: SessionPathNode[], prefix: string): SessionPathNode[] {
  return nodes.map((node) => {
    if (node.kind !== "branch") {
      return node;
    }

    return {
      ...node,
      children: prefixBranchPathKeys(node.children, prefix),
      pathKey: `${prefix}/${node.pathKey}`,
    };
  });
}

function splitSessionPath(path: string): { pathname: string; search: string } {
  const normalizedPath = path.trim();

  if (!normalizedPath) {
    return { pathname: "/", search: "" };
  }

  const questionMarkIndex = normalizedPath.indexOf("?");

  if (questionMarkIndex === -1) {
    return { pathname: normalizedPath, search: "" };
  }

  return {
    pathname: normalizedPath.slice(0, questionMarkIndex) || "/",
    search: normalizedPath.slice(questionMarkIndex),
  };
}

function shouldGroupDirectoryQueryAtPathLevel(
  segments: string[],
  pathname: string,
  search: string,
): boolean {
  return segments.length === 1 && search.length > 0 && pathnameLooksLikeDirectory(pathname);
}

function getSessionTreeLeafLabel(session: SessionSummary): string {
  const { pathname, search } = splitSessionPath(session.path);
  const segments = pathnameSegments(pathname);

  if (shouldGroupDirectoryQueryAtPathLevel(segments, pathname, search)) {
    return "";
  }

  return getSessionLeafLabel(session);
}

function pathnameSegments(pathname: string): string[] {
  return pathname
    .split("/")
    .map((segment) => segment.trim())
    .filter((segment) => segment.length > 0);
}

function pathnameLooksLikeDirectory(path: string): boolean {
  const { pathname } = splitSessionPath(path);

  return pathname.endsWith("/") || !pathnameSegments(pathname).at(-1)?.includes(".");
}
