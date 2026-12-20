import type {
  HeaderEntry,
  OmittedField,
  ProtobufCompareComparison,
  ProtobufCompareCoverage,
  ProtobufDecodeResult,
  ProtobufPart,
  ProtobufSchemaComparison,
  SessionDetail,
  SessionDiffEntry,
  SessionDiffPayload,
  SessionDiffSection,
  SessionSummary,
  TimingBreakdown,
} from "@aiproxy/shared-types";

import { enMessages, type Messages } from "@/i18n/messages/en";

import { redactDiffPayload } from "./redaction.helpers";

const MAX_ENTRY_VALUE_LENGTH = 2_000;
const MAX_BODY_ENTRIES_FOR_AI = 80;
const DEFAULT_BODY_DIFF_CHAR_GUARD = 256_000;

type DiffMessages = Messages["comparePage"]["diffText"];

export type CompareBuildOptions = {
  messages?: DiffMessages;
  bodyDiffMode?: "diff" | "summary";
  expandedBodySections?: Iterable<string>;
  includeBodyForAi: boolean;
  maxBodyCharsForDiff?: number;
  maxBodyEntries?: number;
  redact: boolean;
  /**
   * Confirmed decode results for the request and response sides. Callers must
   * only supply results from the current session's confirmed bindings (or
   * previews that are explicitly marked and therefore excluded here).
   */
  protobuf?: Partial<
    Record<
      ProtobufPart,
      | {
          left?: ProtobufDecodeResult | undefined;
          right?: ProtobufDecodeResult | undefined;
        }
      | undefined
    >
  >;
};

type ProtobufPartOutcome = {
  coverage: ProtobufCompareCoverage;
  comparison: ProtobufCompareComparison;
  schemaComparison: ProtobufSchemaComparison;
  metadataEntries: SessionDiffEntry[];
  entries: SessionDiffEntry[];
  partialNote?: string | undefined;
};

export function buildSessionDiffPayload(
  left: SessionDetail,
  right: SessionDetail,
  options: CompareBuildOptions,
): SessionDiffPayload {
  const messages = options.messages ?? enMessages.comparePage.diffText;
  const requestProtobuf = compareProtobufPart(
    "request",
    options.protobuf?.request,
    options,
    messages,
  );
  const responseProtobuf = compareProtobufPart(
    "response",
    options.protobuf?.response,
    options,
    messages,
  );
  const sections = [
    diffSummary(left.summary, right.summary, messages),
    diffEntries("query", messages.sections.query, left.queryParams, right.queryParams),
    diffEntries(
      "requestHeaders",
      messages.sections.requestHeaders,
      left.requestHeaders,
      right.requestHeaders,
    ),
    diffBody(
      "requestBody",
      messages.sections.requestBody,
      left.requestBody,
      right.requestBody,
      options,
      requestProtobuf,
    ),
    diffEntries(
      "responseHeaders",
      messages.sections.responseHeaders,
      left.responseHeaders,
      right.responseHeaders,
    ),
    diffBody(
      "responseBody",
      messages.sections.responseBody,
      left.responseBody,
      right.responseBody,
      options,
      responseProtobuf,
    ),
    diffTiming(left.timing, right.timing, messages),
  ];

  const payload: SessionDiffPayload = {
    compareMode: "request",
    left: summaryIdentity(left.summary),
    right: summaryIdentity(right.summary),
    sections,
    redacted: false,
    bodyIncluded: options.includeBodyForAi,
  };
  if (options.includeBodyForAi) {
    const outcomes = [requestProtobuf, responseProtobuf].filter(
      (value): value is ProtobufPartOutcome => value !== undefined,
    );
    if (outcomes.length > 0) {
      const reasons = Array.from(new Set(outcomes.flatMap((item) => item.coverage.reasons)));
      const uncomparedFrameIndexes = Array.from(
        new Set(outcomes.flatMap((item) => item.coverage.uncomparedFrameIndexes)),
      ).sort((left, right) => left - right);
      const omittedFields = mergeOmittedFields(
        outcomes.flatMap((item) => item.comparison.omittedFields),
      );
      const partOutcomes: Array<[string, ProtobufPartOutcome]> = [
        ...(requestProtobuf ? [["request", requestProtobuf] as [string, ProtobufPartOutcome]] : []),
        ...(responseProtobuf
          ? [["response", responseProtobuf] as [string, ProtobufPartOutcome]]
          : []),
      ];
      const differences = Array.from(
        new Set(
          partOutcomes.flatMap(([part, item]) =>
            item.schemaComparison.differences.map((difference) =>
              partOutcomes.length > 1 ? `${part}.${difference}` : difference,
            ),
          ),
        ),
      );
      payload.coverage = {
        complete: outcomes.every((item) => item.coverage.complete),
        leftComplete: outcomes.every((item) => item.coverage.leftComplete),
        rightComplete: outcomes.every((item) => item.coverage.rightComplete),
        partial: outcomes.some((item) => item.coverage.partial),
        reasons,
        uncomparedFrameIndexes,
      };
      payload.comparison = {
        visibleFieldsEqual: outcomes.every((item) => item.comparison.visibleFieldsEqual),
        omittedFields,
        partial: outcomes.some((item) => item.comparison.partial),
      };
      payload.schemaComparison = {
        sameSchema: outcomes.every((item) => item.schemaComparison.sameSchema),
        sameMessageType: outcomes.every((item) => item.schemaComparison.sameMessageType),
        sameDescriptorSet: outcomes.every((item) => item.schemaComparison.sameDescriptorSet),
        sameDescriptorSha256: outcomes.every((item) => item.schemaComparison.sameDescriptorSha256),
        sameRpcMethod: outcomes.every((item) => item.schemaComparison.sameRpcMethod),
        differences,
      };
    }
  }

  return options.redact ? redactDiffPayload(payload) : payload;
}

export function getBodyText(
  body: SessionDetail["requestBody"] | SessionDetail["responseBody"],
): string | undefined {
  return body?.inlineText ?? body?.base64Text;
}

function summaryIdentity(summary: SessionSummary) {
  return {
    id: summary.id,
    label: `${summary.method} ${summary.host}${summary.path}`,
    method: summary.method,
    url: summary.url,
    statusCode: summary.statusCode,
    durationMs: summary.durationMs,
    startedAt: summary.startedAt,
  };
}

function diffSummary(
  left: SessionSummary,
  right: SessionSummary,
  messages: DiffMessages,
): SessionDiffSection {
  const entries: SessionDiffEntry[] = [
    compareScalar("Method", left.method, right.method),
    compareScalar("URL", left.url, right.url),
    compareScalar("Status", String(left.statusCode), String(right.statusCode)),
    compareScalar("Duration", `${left.durationMs} ms`, `${right.durationMs} ms`),
    compareScalar("Size", `${left.sizeBytes} bytes`, `${right.sizeBytes} bytes`),
    compareScalar("Protocol", left.protocol, right.protocol),
    compareScalar("MIME", left.responseMimeType ?? "", right.responseMimeType ?? ""),
  ];

  return buildSection("summary", messages.sections.summary, entries);
}

function diffTiming(
  left: TimingBreakdown | undefined,
  right: TimingBreakdown | undefined,
  messages: DiffMessages,
): SessionDiffSection {
  // Millisecond phases only — `connectionReused` is a marker, not a duration.
  const keys = [
    "connectionWaitMs",
    "dnsMs",
    "connectMs",
    "tlsMs",
    "requestSendMs",
    "waitingMs",
    "responseReadMs",
    "totalMs",
  ] as const satisfies readonly (keyof TimingBreakdown)[];
  const entries = keys.map((key) =>
    compareScalar(key, formatTimingValue(left?.[key]), formatTimingValue(right?.[key])),
  );

  return buildSection("timing", messages.sections.timing, entries);
}

function formatTimingValue(value: number | undefined) {
  return value === undefined ? "" : `${value} ms`;
}

function diffEntries(
  key: string,
  title: string,
  leftEntries: HeaderEntry[],
  rightEntries: HeaderEntry[],
): SessionDiffSection {
  const leftMap = collectEntries(leftEntries);
  const rightMap = collectEntries(rightEntries);
  const names = Array.from(new Set([...leftMap.keys(), ...rightMap.keys()])).sort();
  const entries = names.map((name) => {
    const before = leftMap.get(name);
    const after = rightMap.get(name);
    if (before === undefined) {
      return { path: name, kind: "added" as const, after: truncateValue(after) };
    }
    if (after === undefined) {
      return { path: name, kind: "removed" as const, before: truncateValue(before) };
    }
    return {
      path: name,
      kind: before === after ? ("unchanged" as const) : ("changed" as const),
      before: truncateValue(before),
      after: truncateValue(after),
    };
  });

  return buildSection(key, title, entries);
}

function collectEntries(entries: HeaderEntry[]) {
  const map = new Map<string, string[]>();
  for (const entry of entries) {
    const key = entry.name.toLowerCase();
    map.set(key, [...(map.get(key) ?? []), entry.value]);
  }
  return new Map(Array.from(map.entries()).map(([key, values]) => [key, values.join("\n")]));
}

function diffBody(
  key: string,
  title: string,
  leftBody: SessionDetail["requestBody"] | SessionDetail["responseBody"],
  rightBody: SessionDetail["requestBody"] | SessionDetail["responseBody"],
  options: CompareBuildOptions,
  protobufOutcome?: ProtobufPartOutcome,
): SessionDiffSection {
  const messages = options.messages ?? enMessages.comparePage.diffText;
  const leftBodyText = getBodyText(leftBody);
  const rightBodyText = getBodyText(rightBody);
  const metadataEntries = [
    ...diffBodyMetadata(leftBody, rightBody, messages),
    ...(protobufOutcome?.metadataEntries ?? []),
  ];
  const protobufSection =
    options.includeBodyForAi && protobufOutcome
      ? {
          protobuf: {
            part: (key === "requestBody" ? "request" : "response") as ProtobufPart,
            metadataEntries: protobufOutcome.metadataEntries,
            omittedFields: protobufOutcome.comparison.omittedFields,
          },
          ...(protobufOutcome.coverage.partial
            ? {
                partial: true,
                partialReasons: protobufOutcome.coverage.reasons,
              }
            : {}),
        }
      : {};

  if (!leftBody && !rightBody && !protobufOutcome) {
    return buildSection(key, title, [], messages.noneCaptured);
  }

  if (!options.includeBodyForAi) {
    return buildSection(key, title, metadataEntries, messages.excluded);
  }

  if (!leftBodyText && !rightBodyText) {
    if (protobufOutcome) {
      return buildSection(
        key,
        title,
        [...metadataEntries, ...protobufOutcome.entries],
        protobufOutcome.partialNote,
        protobufSection,
      );
    }
    return buildSection(key, title, metadataEntries, messages.notText);
  }

  const expandedBodySections = new Set(options.expandedBodySections ?? []);
  const bodyDiffMode = options.bodyDiffMode ?? "diff";
  if (bodyDiffMode === "summary" && !expandedBodySections.has(key)) {
    return buildSection(key, title, metadataEntries, messages.collapsed, {
      canExpand: true,
      ...protobufSection,
    });
  }

  const totalBodyChars = (leftBodyText?.length ?? 0) + (rightBodyText?.length ?? 0);
  const maxBodyChars = options.maxBodyCharsForDiff ?? DEFAULT_BODY_DIFF_CHAR_GUARD;
  if (totalBodyChars > maxBodyChars) {
    return buildSection(
      key,
      title,
      metadataEntries,
      messages.sizeGuard
        .replace("{{total}}", formatNumber(totalBodyChars))
        .replace("{{limit}}", formatNumber(maxBodyChars)),
      { truncated: true, truncationReason: messages.sizeGuardReason },
    );
  }

  if (protobufOutcome) {
    const entries = [...protobufOutcome.entries];
    const entryLimit = options.maxBodyEntries ?? MAX_BODY_ENTRIES_FOR_AI;
    const truncated = entries.length > entryLimit;
    return buildSection(
      key,
      title,
      [...metadataEntries, ...entries.slice(0, entryLimit)],
      protobufOutcome.partialNote,
      {
        ...protobufSection,
        counts: countEntries([...metadataEntries, ...entries]),
        totalEntries: metadataEntries.length + entries.length,
        truncated,
        ...(truncated
          ? { truncationReason: messages.entryLimit.replace("{{count}}", String(entryLimit)) }
          : {}),
      },
    );
  }

  const entryLimit = options.maxBodyEntries ?? MAX_BODY_ENTRIES_FOR_AI;
  const leftJson = parseJson(leftBodyText);
  const rightJson = parseJson(rightBodyText);
  const entries =
    leftJson.ok && rightJson.ok
      ? diffJsonValues("$", leftJson.value, rightJson.value)
      : diffTextLines(leftBodyText ?? "", rightBodyText ?? "");

  if (leftJson.ok && rightJson.ok) {
    const truncated = entries.length > entryLimit;
    return buildSection(
      key,
      title,
      entries.slice(0, entryLimit),
      buildBodyNote(leftBody, rightBody, messages),
      {
        counts: countEntries(entries),
        totalEntries: entries.length,
        truncated,
        ...(truncated
          ? { truncationReason: messages.entryLimit.replace("{{count}}", String(entryLimit)) }
          : {}),
      },
    );
  }

  const truncated = entries.length > entryLimit;
  return buildSection(
    key,
    title,
    entries.slice(0, entryLimit),
    buildBodyNote(leftBody, rightBody, messages),
    {
      counts: countEntries(entries),
      totalEntries: entries.length,
      truncated,
      ...(truncated
        ? { truncationReason: messages.entryLimit.replace("{{count}}", String(entryLimit)) }
        : {}),
    },
  );
}

function mergeOmittedFields(fields: OmittedField[]): OmittedField[] {
  const merged = new Map<string, OmittedField>();
  for (const field of fields) {
    const key = `${field.path}\u0000${field.reason}`;
    const existing = merged.get(key);
    if (existing) {
      existing.count += field.count;
    } else {
      merged.set(key, { ...field });
    }
  }
  return Array.from(merged.values()).sort((left, right) =>
    left.path === right.path
      ? left.reason.localeCompare(right.reason)
      : left.path.localeCompare(right.path),
  );
}

function compareLabel(
  messages: DiffMessages,
  key: string,
  fallback: string,
  vars?: Record<string, string>,
): string {
  const template = (messages as unknown as Record<string, unknown>)[key];
  let value = typeof template === "string" ? template : fallback;
  if (vars) {
    for (const [name, replacement] of Object.entries(vars)) {
      value = value.replace(new RegExp(`\\{\\{${name}\\}\\}`, "g"), replacement);
    }
  }
  return value;
}

function terminationLabel(result: ProtobufDecodeResult, messages: DiffMessages): string {
  const termination = result.termination;
  if (termination.applicability === "notApplicable") {
    return compareLabel(messages, "protobufTerminationNotApplicable", "Not applicable");
  }
  switch (termination.trust) {
    case "valid":
      return compareLabel(
        messages,
        "protobufTerminationValid",
        "Termination valid (code {{code}})",
        { code: String(termination.code ?? "") },
      );
    case "absent":
      return compareLabel(messages, "protobufTerminationAbsent", "Termination state absent");
    case "invalid":
      return compareLabel(
        messages,
        "protobufTerminationInvalid",
        "Termination invalid: {{reason}}",
        { reason: termination.reason ?? "" },
      );
    case "conflicting":
      return compareLabel(
        messages,
        "protobufTerminationConflicting",
        "Termination conflicting: {{reason}}",
        { reason: termination.reason ?? "" },
      );
  }
}

function provisionalCoverageReasonList(result: ProtobufDecodeResult | undefined): string[] {
  if (!result) return ["missingDecode"];
  const reasons = result.bodyCoverage.reasons;
  const list: string[] = [];
  if (result.bodyAvailability === "bodyUnavailable") list.push("bodyUnavailable");
  if (reasons.captureTruncated) list.push("captureTruncated");
  if (reasons.decodeLimit) list.push("decodeLimit");
  if (reasons.outputTruncated) list.push("outputTruncated");
  if (reasons.httpLayerUnresolved) list.push("httpLayerUnresolved");
  if (reasons.decodeErrorFrames) list.push("decodeErrorFrames");
  if (reasons.unknownFields) list.push("unknownFields");
  if (reasons.bodyUnavailable) list.push("bodyUnavailable");
  if (result.partial && list.length === 0) list.push("partial");
  return Array.from(new Set(list));
}

function compareSchemaSelections(
  left: ProtobufDecodeResult,
  right: ProtobufDecodeResult,
): ProtobufSchemaComparison {
  const leftSelection = left.selection;
  const rightSelection = right.selection;
  const sameMessageType =
    leftSelection?.messageType !== undefined &&
    leftSelection.messageType === rightSelection?.messageType;
  const sameDescriptorSet =
    leftSelection?.descriptorSetId !== undefined &&
    leftSelection.descriptorSetId === rightSelection?.descriptorSetId;
  const sameDescriptorSha256 =
    leftSelection?.sha256 !== undefined && leftSelection.sha256 === rightSelection?.sha256;
  const sameRpcMethod =
    leftSelection?.service === rightSelection?.service &&
    leftSelection?.method === rightSelection?.method;
  const differences: string[] = [];
  if (!sameMessageType) differences.push("messageType");
  if (!sameDescriptorSet) differences.push("descriptorSetId");
  if (!sameDescriptorSha256) differences.push("descriptorSha256");
  if (!sameRpcMethod) differences.push("rpcMethod");
  return {
    sameSchema: differences.length === 0,
    sameMessageType,
    sameDescriptorSet,
    sameDescriptorSha256,
    sameRpcMethod,
    differences,
  };
}

function unconfirmedOutcome(
  part: ProtobufPart,
  left: ProtobufDecodeResult | undefined,
  right: ProtobufDecodeResult | undefined,
  messages: DiffMessages,
): ProtobufPartOutcome {
  const reasons = ["typeUnconfirmed"];
  const note = compareLabel(
    messages,
    "protobufNotConfirmed",
    "Decoded fields are unavailable or the Protobuf type is not confirmed; decoded fields are not compared.",
  );
  return {
    coverage: {
      complete: false,
      leftComplete: false,
      rightComplete: false,
      partial: true,
      reasons,
      uncomparedFrameIndexes: [],
    },
    comparison: { visibleFieldsEqual: false, omittedFields: [], partial: true },
    schemaComparison: {
      sameSchema: false,
      sameMessageType: false,
      sameDescriptorSet: false,
      sameDescriptorSha256: false,
      sameRpcMethod: false,
      differences: ["typeUnconfirmed"],
    },
    metadataEntries: [
      compareScalar(
        `protobuf.${part}.resolution`,
        left?.resolution ?? "missing",
        right?.resolution ?? "missing",
      ),
    ],
    entries: [],
    partialNote: note,
  };
}

function compareProtobufPart(
  part: ProtobufPart,
  pair:
    | {
        left?: ProtobufDecodeResult | undefined;
        right?: ProtobufDecodeResult | undefined;
      }
    | undefined,
  options: CompareBuildOptions,
  messages: DiffMessages,
): ProtobufPartOutcome | undefined {
  if (!pair || (!pair.left && !pair.right)) return undefined;
  if (!options.includeBodyForAi) return undefined;
  const left = pair.left;
  const right = pair.right;
  if (left?.resolution !== "confirmed" || right?.resolution !== "confirmed") {
    return unconfirmedOutcome(part, left, right, messages);
  }

  const leftReasons = provisionalCoverageReasonList(left);
  const rightReasons = provisionalCoverageReasonList(right);
  const reasons = Array.from(new Set([...leftReasons, ...rightReasons]));
  const leftComplete = left.bodyCoverage.complete === true && leftReasons.length === 0;
  const rightComplete = right.bodyCoverage.complete === true && rightReasons.length === 0;
  const complete = leftComplete && rightComplete;
  const uncomparedFrameIndexes = Array.from(
    new Set([
      ...left.frames
        .filter(
          (frame) =>
            frame.kind === "data" &&
            !left.bodyCoverage.decodedDataFrameIndexes.includes(frame.index),
        )
        .map((frame) => frame.index),
      ...right.frames
        .filter(
          (frame) =>
            frame.kind === "data" &&
            !right.bodyCoverage.decodedDataFrameIndexes.includes(frame.index),
        )
        .map((frame) => frame.index),
    ]),
  ).sort((a, b) => a - b);
  const schemaComparison = compareSchemaSelections(left, right);
  const omittedFields = mergeOmittedFields([
    ...(left.omittedFields ?? []),
    ...(right.omittedFields ?? []),
  ]);

  const leftProjected = projectedProtobufValue(left);
  const rightProjected = projectedProtobufValue(right);
  const visibleFieldsEqual =
    complete && JSON.stringify(leftProjected) === JSON.stringify(rightProjected);
  const entries = complete ? diffJsonValues("$", leftProjected, rightProjected) : [];
  const metadataEntries: SessionDiffEntry[] = [
    compareScalar(
      `protobuf.${part}.messageType`,
      left.selection?.messageType ?? "",
      right.selection?.messageType ?? "",
    ),
    compareScalar(
      `protobuf.${part}.descriptorSha256`,
      left.selection?.sha256 ?? "",
      right.selection?.sha256 ?? "",
    ),
    compareScalar(
      `protobuf.${part}.termination`,
      terminationLabel(left, messages),
      terminationLabel(right, messages),
    ),
    compareScalar(
      `protobuf.${part}.coverage`,
      leftComplete
        ? compareLabel(messages, "protobufCoverageComplete", "Body coverage complete")
        : compareLabel(messages, "protobufCoveragePartial", "Body coverage partial: {{reasons}}", {
            reasons: leftReasons.join(", ") || "partial",
          }),
      rightComplete
        ? compareLabel(messages, "protobufCoverageComplete", "Body coverage complete")
        : compareLabel(messages, "protobufCoveragePartial", "Body coverage partial: {{reasons}}", {
            reasons: rightReasons.join(", ") || "partial",
          }),
    ),
    compareScalar(
      `protobuf.${part}.schema`,
      describeProtobufSchema(left),
      describeProtobufSchema(right),
    ),
    compareScalar(
      `protobuf.${part}.schemaMatches`,
      schemaComparison.sameSchema
        ? compareLabel(messages, "protobufSchemaSame", "Same schema")
        : compareLabel(messages, "protobufSchemaDiffers", "Schema differs: {{differences}}", {
            differences: schemaComparison.differences.join(", "),
          }),
      schemaComparison.sameSchema
        ? compareLabel(messages, "protobufSchemaSame", "Same schema")
        : compareLabel(messages, "protobufSchemaDiffers", "Schema differs: {{differences}}", {
            differences: schemaComparison.differences.join(", "),
          }),
    ),
    compareScalar(
      `protobuf.${part}.visibleFields`,
      visibleFieldsEqual
        ? compareLabel(
            messages,
            "protobufVisibleFieldsUnchanged",
            "Visible fields unchanged (omitted fields were not compared)",
          )
        : compareLabel(
            messages,
            "protobufVisibleFieldsChanged",
            "Visible fields differ or coverage is incomplete",
          ),
      visibleFieldsEqual
        ? compareLabel(
            messages,
            "protobufVisibleFieldsUnchanged",
            "Visible fields unchanged (omitted fields were not compared)",
          )
        : compareLabel(
            messages,
            "protobufVisibleFieldsChanged",
            "Visible fields differ or coverage is incomplete",
          ),
    ),
    compareScalar(
      `protobuf.${part}.omittedFields`,
      compareLabel(messages, "protobufOmittedFields", "Omitted fields: {{count}} (not compared)", {
        count: String(left.omittedFields?.length ?? 0),
      }),
      compareLabel(messages, "protobufOmittedFields", "Omitted fields: {{count}} (not compared)", {
        count: String(right.omittedFields?.length ?? 0),
      }),
    ),
  ];

  const partialNote = complete
    ? undefined
    : compareLabel(
        messages,
        "protobufPartialNote",
        "Partial Protobuf comparison; equality is limited to visible fields and complete coverage.",
      );
  return {
    coverage: {
      complete,
      leftComplete,
      rightComplete,
      partial: !complete,
      reasons,
      uncomparedFrameIndexes,
    },
    comparison: {
      visibleFieldsEqual,
      omittedFields,
      partial: !complete,
    },
    schemaComparison,
    metadataEntries,
    entries,
    partialNote,
  };
}

function describeProtobufSchema(result: ProtobufDecodeResult): string {
  const messageType = result.selection?.messageType ?? "";
  const sha256 = result.selection?.sha256;
  return sha256 ? `${messageType} (${sha256.slice(0, 12)})` : messageType;
}

/** Only the projected decoded data frames participate; trailers/metadata are compared separately. */
function projectedProtobufValue(result: ProtobufDecodeResult): unknown {
  const decodedFrames = result.frames
    .filter((frame) => frame.kind === "data")
    .map((frame) =>
      frame.decoded === null || frame.decoded === undefined
        ? { error: frame.error?.code ?? "undecoded" }
        : frame.decoded,
    );
  if (decodedFrames.length === 1) return decodedFrames[0];
  return decodedFrames;
}

function diffBodyMetadata(
  leftBody: SessionDetail["requestBody"] | SessionDetail["responseBody"],
  rightBody: SessionDetail["requestBody"] | SessionDetail["responseBody"],
  messages: DiffMessages,
): SessionDiffEntry[] {
  return [
    compareScalar(
      "body.sizeBytes",
      describeBodySize(leftBody, messages),
      describeBodySize(rightBody, messages),
    ),
    compareScalar("body.mimeType", leftBody?.mimeType ?? "", rightBody?.mimeType ?? ""),
    compareScalar("body.encoding", leftBody?.encoding ?? "", rightBody?.encoding ?? ""),
    compareScalar(
      "body.text",
      describeTextAvailability(leftBody, messages),
      describeTextAvailability(rightBody, messages),
    ),
    compareScalar(
      "body.truncated",
      describeBoolean(leftBody?.truncated),
      describeBoolean(rightBody?.truncated),
    ),
  ];
}

function describeBodySize(
  body: SessionDetail["requestBody"] | SessionDetail["responseBody"],
  messages: DiffMessages,
) {
  return body ? messages.bytes.replace("{{value}}", String(body.sizeBytes)) : messages.noBody;
}

function describeTextAvailability(
  body: SessionDetail["requestBody"] | SessionDetail["responseBody"],
  messages: DiffMessages,
) {
  if (!body) {
    return messages.noBody;
  }
  if (getBodyText(body)) {
    return messages.textAvailable;
  }
  if (body.textDeferred) {
    return messages.textDeferred;
  }
  return messages.binary;
}

function describeBoolean(value: boolean | undefined) {
  return value === undefined ? "" : String(value);
}

function buildBodyNote(
  leftBody: SessionDetail["requestBody"] | SessionDetail["responseBody"],
  rightBody: SessionDetail["requestBody"] | SessionDetail["responseBody"],
  messages: DiffMessages,
) {
  return leftBody?.truncated || rightBody?.truncated ? messages.capturedTruncated : undefined;
}

function parseJson(value: string | undefined): { ok: true; value: unknown } | { ok: false } {
  if (!value?.trim()) {
    return { ok: false };
  }

  try {
    return { ok: true, value: JSON.parse(value) };
  } catch {
    return { ok: false };
  }
}

function diffJsonValues(path: string, left: unknown, right: unknown): SessionDiffEntry[] {
  if (JSON.stringify(left) === JSON.stringify(right)) {
    return [
      { path, kind: "unchanged", before: stringifyValue(left), after: stringifyValue(right) },
    ];
  }

  if (isRecord(left) && isRecord(right)) {
    const keys = Array.from(new Set([...Object.keys(left), ...Object.keys(right)])).sort();
    return keys.flatMap((key) => {
      const nextPath = `${path}.${key}`;
      if (!(key in left))
        return [{ path: nextPath, kind: "added" as const, after: stringifyValue(right[key]) }];
      if (!(key in right))
        return [{ path: nextPath, kind: "removed" as const, before: stringifyValue(left[key]) }];
      return diffJsonValues(nextPath, left[key], right[key]);
    });
  }

  if (Array.isArray(left) && Array.isArray(right)) {
    const length = Math.max(left.length, right.length);
    return Array.from({ length }, (_, index) => {
      const nextPath = `${path}[${index}]`;
      if (index >= left.length)
        return [{ path: nextPath, kind: "added" as const, after: stringifyValue(right[index]) }];
      if (index >= right.length)
        return [{ path: nextPath, kind: "removed" as const, before: stringifyValue(left[index]) }];
      return diffJsonValues(nextPath, left[index], right[index]);
    }).flat();
  }

  return [
    {
      path,
      kind: "changed",
      before: stringifyValue(left),
      after: stringifyValue(right),
    },
  ];
}

function diffTextLines(left: string, right: string): SessionDiffEntry[] {
  const leftLines = left.split(/\r?\n/);
  const rightLines = right.split(/\r?\n/);
  const length = Math.max(leftLines.length, rightLines.length);

  return Array.from({ length }, (_, index) => {
    const before = leftLines[index];
    const after = rightLines[index];
    if (before === undefined)
      return { path: `line ${index + 1}`, kind: "added" as const, after: truncateValue(after) };
    if (after === undefined)
      return { path: `line ${index + 1}`, kind: "removed" as const, before: truncateValue(before) };
    return {
      path: `line ${index + 1}`,
      kind: before === after ? ("unchanged" as const) : ("changed" as const),
      before: truncateValue(before),
      after: truncateValue(after),
    };
  }).filter((entry) => entry.kind !== "unchanged" || entry.before);
}

function compareScalar(path: string, before: string, after: string): SessionDiffEntry {
  return {
    path,
    kind: before === after ? "unchanged" : "changed",
    before: truncateValue(before),
    after: truncateValue(after),
  };
}

function buildSection(
  key: string,
  title: string,
  entries: SessionDiffEntry[],
  note?: string,
  metadata: {
    canExpand?: boolean;
    counts?: {
      added: number;
      changed: number;
      removed: number;
      unchanged: number;
    };
    totalEntries?: number;
    truncated?: boolean;
    truncationReason?: string;
    partial?: boolean;
    partialReasons?: string[];
    protobuf?: SessionDiffSection["protobuf"];
  } = {},
): SessionDiffSection {
  return {
    key,
    title,
    ...countEntries(entries, metadata.counts),
    entries,
    ...(metadata.canExpand !== undefined ? { canExpand: metadata.canExpand } : {}),
    ...(note ? { note } : {}),
    ...(metadata.totalEntries !== undefined ? { totalEntries: metadata.totalEntries } : {}),
    ...(metadata.truncated !== undefined ? { truncated: metadata.truncated } : {}),
    ...(metadata.truncationReason ? { truncationReason: metadata.truncationReason } : {}),
    ...(metadata.partial ? { partial: true } : {}),
    ...(metadata.partialReasons ? { partialReasons: metadata.partialReasons } : {}),
    ...(metadata.protobuf ? { protobuf: metadata.protobuf } : {}),
  };
}

function countEntries(
  entries: SessionDiffEntry[],
  override?: { added: number; changed: number; removed: number; unchanged: number },
) {
  if (override) {
    return override;
  }

  return {
    added: entries.filter((entry) => entry.kind === "added").length,
    removed: entries.filter((entry) => entry.kind === "removed").length,
    changed: entries.filter((entry) => entry.kind === "changed").length,
    unchanged: entries.filter((entry) => entry.kind === "unchanged").length,
  };
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function stringifyValue(value: unknown) {
  return truncateValue(typeof value === "string" ? value : JSON.stringify(value));
}

function truncateValue(value: string | undefined) {
  if (value === undefined) {
    return undefined;
  }
  return value.length > MAX_ENTRY_VALUE_LENGTH
    ? `${value.slice(0, MAX_ENTRY_VALUE_LENGTH)}...`
    : value;
}

function formatNumber(value: number) {
  return new Intl.NumberFormat("en-US").format(value);
}
