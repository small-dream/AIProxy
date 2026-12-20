import type {
  BodyAvailability,
  BodyReference,
  HeaderEntry,
  ProtobufBodyCoverageReasons,
  ProtobufDecodeResult,
  ProtobufDescriptorSetSummary,
  ProtobufFrame,
  ProtobufFramingInfo,
  SessionDetail,
  SessionSummary,
  TerminationTrust,
  TypeResolution,
} from "@aiproxy/shared-types";

import type { TranslationKey } from "@/i18n";

export const HEX_PREVIEW_MAX_BYTES = 1024;
const GRPC_FRAME_HEADER_BYTES = 5;

function normalizeMimeType(value: string | undefined): string {
  return value?.split(";")[0]?.trim().toLowerCase() ?? "";
}

function headerValues(headers: HeaderEntry[] | undefined, name: string): string[] {
  const normalized = name.toLowerCase();
  return (headers ?? [])
    .filter((header) => header.name.toLowerCase() === normalized)
    .map((header) => normalizeMimeType(header.value))
    .filter(Boolean);
}

function sessionMimeTypes(summary: SessionSummary, detail?: SessionDetail): string[] {
  const values = new Set<string>();
  for (const value of [
    detail?.requestBody?.mimeType,
    detail?.responseBody?.mimeType,
    summary.responseMimeType,
    ...headerValues(detail?.requestHeaders, "content-type"),
    ...headerValues(detail?.responseHeaders, "content-type"),
  ]) {
    const normalized = normalizeMimeType(value);
    if (normalized) values.add(normalized);
  }
  return [...values];
}

/**
 * Whether the session is a gRPC / gRPC-Web RPC (as opposed to bare Protobuf).
 * RPC sessions may offer an unconfirmed path-based candidate preview; bare
 * Protobuf never guesses a type.
 */
export function isGrpcProtobufSession(summary: SessionSummary, detail?: SessionDetail): boolean {
  const protocols = [summary.protocol, summary.applicationProtocol]
    .filter((value): value is string => typeof value === "string" && value.length > 0)
    .map((value) => value.toLowerCase());
  if (protocols.some((value) => value.includes("grpc"))) {
    return true;
  }
  return sessionMimeTypes(summary, detail).some((mime) => mime.startsWith("application/grpc"));
}

export const PROTOBUF_RESOLUTION_LABEL_KEYS = {
  ambiguous: "inspector.protobuf.resolution.ambiguous",
  candidate: "inspector.protobuf.resolution.candidate",
  confirmed: "inspector.protobuf.resolution.confirmed",
  missingDescriptor: "inspector.protobuf.resolution.missingDescriptor",
  missingType: "inspector.protobuf.resolution.missingType",
  unconfirmedType: "inspector.protobuf.resolution.unconfirmedType",
  unsupported: "inspector.protobuf.resolution.unsupported",
} satisfies Record<TypeResolution, TranslationKey>;

export const PROTOBUF_RESOLUTION_DESCRIPTION_KEYS = {
  ambiguous: "inspector.protobuf.resolutionDescriptions.ambiguous",
  candidate: "inspector.protobuf.candidateNotice",
  missingDescriptor: "inspector.protobuf.resolutionDescriptions.missingDescriptor",
  missingType: "inspector.protobuf.resolutionDescriptions.missingType",
  unconfirmedType: "inspector.protobuf.resolutionDescriptions.unconfirmedType",
  unsupported: "inspector.protobuf.resolutionDescriptions.unsupported",
} satisfies Partial<Record<TypeResolution, TranslationKey>>;

export function isResolvedProtobufResolution(resolution: TypeResolution): boolean {
  return resolution === "confirmed" || resolution === "candidate";
}

export const PROTOBUF_COVERAGE_REASON_ORDER: ReadonlyArray<keyof ProtobufBodyCoverageReasons> = [
  "captureTruncated",
  "decodeLimit",
  "outputTruncated",
  "httpLayerUnresolved",
  "decodeErrorFrames",
  "unknownFields",
  "bodyUnavailable",
];

export const PROTOBUF_COVERAGE_REASON_KEYS = {
  bodyUnavailable: "inspector.protobuf.coverage.reasons.bodyUnavailable",
  captureTruncated: "inspector.protobuf.coverage.reasons.captureTruncated",
  decodeErrorFrames: "inspector.protobuf.coverage.reasons.decodeErrorFrames",
  decodeLimit: "inspector.protobuf.coverage.reasons.decodeLimit",
  httpLayerUnresolved: "inspector.protobuf.coverage.reasons.httpLayerUnresolved",
  outputTruncated: "inspector.protobuf.coverage.reasons.outputTruncated",
  unknownFields: "inspector.protobuf.coverage.reasons.unknownFields",
} satisfies Record<keyof ProtobufBodyCoverageReasons, TranslationKey>;

export function getProtobufCoverageReasons(
  reasons: ProtobufBodyCoverageReasons,
): Array<{ key: keyof ProtobufBodyCoverageReasons; labelKey: TranslationKey }> {
  return PROTOBUF_COVERAGE_REASON_ORDER.filter((key) => reasons[key] === true).map((key) => ({
    key,
    labelKey: PROTOBUF_COVERAGE_REASON_KEYS[key],
  }));
}

export const BODY_AVAILABILITY_LABEL_KEYS = {
  bodyUnavailable: "inspector.protobuf.availability.bodyUnavailable",
  present: "inspector.protobuf.availability.present",
  provablyEmpty: "inspector.protobuf.availability.provablyEmpty",
} satisfies Record<BodyAvailability, TranslationKey>;

export const BODY_AVAILABILITY_REASON_KEYS: Record<string, TranslationKey> = {
  captureBodyDropped: "inspector.protobuf.bodyReason.captureBodyDropped",
  captureStateUnknown: "inspector.protobuf.bodyReason.captureStateUnknown",
};

export function isPartialProtobufResult(result: ProtobufDecodeResult): boolean {
  return (
    result.partial === true ||
    result.bodyCoverage.complete !== true ||
    result.bodyAvailability === "bodyUnavailable"
  );
}

export const TERMINATION_TRUST_KEYS = {
  absent: "inspector.protobuf.trust.absent",
  conflicting: "inspector.protobuf.trust.conflicting",
  invalid: "inspector.protobuf.trust.invalid",
  valid: "inspector.protobuf.trust.valid",
} satisfies Record<TerminationTrust, TranslationKey>;

export function getTerminationTrustKey(trust: TerminationTrust): TranslationKey {
  return TERMINATION_TRUST_KEYS[trust];
}

export type ProtobufStatusSummary = {
  severity: "success" | "error" | "warning";
  headlineKey: TranslationKey;
  trustKey: TranslationKey;
  code?: number;
  name?: string;
  message?: string;
  source?: string;
  reason?: string;
  detailsPresent?: boolean;
  detailsLength?: number;
};

/**
 * Builds the gRPC status Alert model for an RPC response. Returns null for
 * requests, bare Protobuf, and any other `notApplicable` termination so those
 * directions are never presented as failed or partial because of status.
 *
 * A non-`valid` termination trust can never produce a success alert, even when
 * the captured status code is 0.
 */
export function describeGrpcStatus(result: ProtobufDecodeResult): ProtobufStatusSummary | null {
  const { status, termination } = result;
  if (termination.applicability !== "responseRpc") {
    return null;
  }

  const trustKey = getTerminationTrustKey(termination.trust);
  const common = {
    trustKey,
    ...(status.code !== undefined
      ? { code: status.code }
      : termination.code !== undefined
        ? { code: termination.code }
        : {}),
    ...(status.name ? { name: status.name } : {}),
    ...(status.message ? { message: status.message } : {}),
    ...(status.source || termination.source ? { source: status.source ?? termination.source } : {}),
    ...(status.reason || termination.reason ? { reason: status.reason ?? termination.reason } : {}),
    ...(status.detailsPresent !== undefined ? { detailsPresent: status.detailsPresent } : {}),
    ...(status.detailsLength !== undefined ? { detailsLength: status.detailsLength } : {}),
  };

  if (termination.trust === "conflicting") {
    return { ...common, headlineKey: "inspector.protobuf.status.conflicting", severity: "error" };
  }

  if (termination.trust === "invalid" || status.state === "invalid") {
    return { ...common, headlineKey: "inspector.protobuf.status.invalid", severity: "error" };
  }

  if (termination.trust === "absent") {
    return { ...common, headlineKey: "inspector.protobuf.status.absent", severity: "warning" };
  }

  if (status.state === "ok") {
    return { ...common, headlineKey: "inspector.protobuf.status.ok", severity: "success" };
  }

  if (status.state === "error") {
    return { ...common, headlineKey: "inspector.protobuf.status.error", severity: "error" };
  }

  if (status.state === "absent") {
    return { ...common, headlineKey: "inspector.protobuf.status.absent", severity: "warning" };
  }

  return { ...common, headlineKey: "inspector.protobuf.status.invalid", severity: "error" };
}

export const FRAMING_KIND_LABEL_KEYS: Record<ProtobufFramingInfo["kind"], TranslationKey> = {
  grpc: "inspector.protobuf.framing.kinds.grpc",
  grpcWebBinary: "inspector.protobuf.framing.kinds.grpcWebBinary",
  grpcWebText: "inspector.protobuf.framing.kinds.grpcWebText",
  rawProtobuf: "inspector.protobuf.framing.kinds.rawProtobuf",
};

export const BODY_LAYER_SOURCE_LABEL_KEYS: Record<
  NonNullable<ProtobufFramingInfo["bodyLayerSource"]>,
  TranslationKey
> = {
  decoded: "inspector.protobuf.framing.layerSources.decoded",
  identity: "inspector.protobuf.framing.layerSources.identity",
  undecoded: "inspector.protobuf.framing.layerSources.undecoded",
  unknown: "inspector.protobuf.framing.layerSources.unknown",
};

export function shortenSha256(sha256: string | undefined, length = 12): string {
  if (!sha256) return "";
  return sha256.length > length ? `${sha256.slice(0, length)}…` : sha256;
}

export function formatCompactByteSize(sizeBytes: number): string {
  if (!Number.isFinite(sizeBytes) || sizeBytes < 0) return "0 B";
  if (sizeBytes < 1024) return `${sizeBytes} B`;
  if (sizeBytes < 1024 * 1024) return `${(sizeBytes / 1024).toFixed(2)} KB`;
  return `${(sizeBytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function formatProtobufTimestamp(isoTimestamp: string, locale: string): string {
  const date = new Date(isoTimestamp);
  if (Number.isNaN(date.getTime())) return isoTimestamp;
  try {
    return date.toLocaleString(locale);
  } catch {
    return isoTimestamp;
  }
}

export function resolveDescriptorName(
  descriptorSets: readonly ProtobufDescriptorSetSummary[] | undefined,
  descriptorSetId: string | undefined,
): string | undefined {
  if (!descriptorSetId) return undefined;
  return descriptorSets?.find((entry) => entry.id === descriptorSetId)?.name;
}

export type ProtobufHexPreview = {
  bytes: Uint8Array;
  totalBytes: number;
  truncated: boolean;
  startOffset: number;
};

export type ProtobufHexRow = {
  offset: string;
  hex: string;
  ascii: string;
};

function base64DecodedLength(base64: string): number {
  if (base64.length === 0) return 0;
  let padding = 0;
  if (base64[base64.length - 1] === "=") padding += 1;
  if (base64.length > 1 && base64[base64.length - 2] === "=") padding += 1;
  return Math.floor(base64.length / 4) * 3 - padding;
}

function bodyByteLength(body: BodyReference): number | undefined {
  if (body.base64Text !== undefined) {
    return base64DecodedLength(body.base64Text);
  }
  if (body.inlineText !== undefined) {
    return new TextEncoder().encode(body.inlineText).length;
  }
  return undefined;
}

/**
 * Reads at most `length` bytes starting at `start` out of the local body
 * reference. Base64 slices are extracted at quantum alignment so previewing a
 * frame never decodes the whole body.
 */
export function readBodyByteRange(
  body: BodyReference,
  start: number,
  length: number,
): Uint8Array | undefined {
  if (!Number.isInteger(start) || start < 0 || length <= 0) {
    return undefined;
  }

  if (body.base64Text !== undefined) {
    const base64 = body.base64Text;
    if (base64.length === 0) return new Uint8Array(0);
    const alignedStartByte = Math.floor(start / 3) * 3;
    const charStart = (alignedStartByte / 3) * 4;
    const alignedEndByte = Math.ceil((start + length) / 3) * 3;
    const charEnd = Math.min(base64.length, (alignedEndByte / 3) * 4);
    if (charEnd <= charStart) return undefined;
    const chars = base64.slice(charStart, charEnd);
    let decoded: Uint8Array;
    try {
      const binary = atob(chars);
      decoded = Uint8Array.from(binary, (char) => char.charCodeAt(0));
    } catch {
      return undefined;
    }
    const lead = start - alignedStartByte;
    return decoded.subarray(lead, Math.min(decoded.length, lead + length));
  }

  if (body.inlineText !== undefined) {
    const encoded = new TextEncoder().encode(body.inlineText);
    if (start >= encoded.length) return undefined;
    return encoded.subarray(start, Math.min(encoded.length, start + length));
  }

  return undefined;
}

/** First `maxBytes` of the captured body for the local, bounded hex preview. */
export function buildBodyPrefixHexPreview(
  body: BodyReference | undefined,
  maxBytes = HEX_PREVIEW_MAX_BYTES,
): ProtobufHexPreview | undefined {
  if (!body) return undefined;
  const totalBytes = bodyByteLength(body);
  if (totalBytes === undefined) return undefined;
  if (totalBytes === 0) {
    return { bytes: new Uint8Array(0), startOffset: 0, totalBytes: 0, truncated: false };
  }
  const take = Math.min(maxBytes, totalBytes);
  const bytes = readBodyByteRange(body, 0, take);
  if (!bytes || bytes.length !== take) return undefined;
  return {
    bytes,
    startOffset: 0,
    totalBytes,
    truncated: totalBytes > bytes.length,
  };
}

/**
 * Bounded raw-frame preview. Only frames whose offsets are relative to the
 * captured body bytes (`offsetBasis: "body"`) can be mapped without decoding
 * an outer transport layer; for other bases the pane shows the captured body
 * prefix instead of fabricating per-frame bytes.
 */
export function buildFrameHexPreview(
  body: BodyReference | undefined,
  frame: Pick<ProtobufFrame, "offset" | "length">,
  framing: ProtobufFramingInfo | undefined,
  maxBytes = HEX_PREVIEW_MAX_BYTES,
): ProtobufHexPreview | undefined {
  if (!body || !framing || framing.offsetBasis !== "body") return undefined;
  const headerBytes = framing.kind === "rawProtobuf" ? 0 : GRPC_FRAME_HEADER_BYTES;
  const totalBytes = headerBytes + frame.length;
  if (totalBytes <= 0) return undefined;
  if (!Number.isInteger(frame.offset) || frame.offset < 0) return undefined;
  const take = Math.min(totalBytes, maxBytes);
  const bytes = readBodyByteRange(body, frame.offset, take);
  if (!bytes || bytes.length !== take) return undefined;
  return {
    bytes,
    startOffset: frame.offset,
    totalBytes,
    truncated: totalBytes > bytes.length,
  };
}

export function formatHexPreviewRows(
  bytes: Uint8Array,
  baseOffset = 0,
  bytesPerRow = 16,
): ProtobufHexRow[] {
  const rows: ProtobufHexRow[] = [];
  for (let index = 0; index < bytes.length; index += bytesPerRow) {
    const slice = bytes.subarray(index, Math.min(bytes.length, index + bytesPerRow));
    let hex = "";
    let ascii = "";
    for (let column = 0; column < bytesPerRow; column += 1) {
      if (column < slice.length) {
        const value = slice[column] as number;
        hex += value.toString(16).padStart(2, "0");
        ascii += value >= 0x20 && value <= 0x7e ? String.fromCharCode(value) : ".";
      } else {
        hex += "  ";
      }
      if (column < bytesPerRow - 1) {
        hex += " ";
      }
    }
    rows.push({
      offset: (baseOffset + index).toString(16).padStart(8, "0"),
      hex,
      ascii,
    });
  }
  return rows;
}

/** Live hex contains just the payload. Offsets include the gRPC frame header. */
export function formatLiveGrpcPayload(hex: string, frameOffset: number): string {
  const bytes = Uint8Array.from(hex.match(/../g) ?? [], (pair) => Number.parseInt(pair, 16));
  return formatHexPreviewRows(bytes, frameOffset + GRPC_FRAME_HEADER_BYTES)
    .map((row) => `${row.offset}  ${row.hex}  ${row.ascii}`)
    .join("\n");
}

export function getProtobufErrorHintKey(code: string): TranslationKey | undefined {
  switch (code) {
    case "SESSION_NOT_COMPLETED":
      return "inspector.protobuf.errorHints.sessionNotCompleted";
    case "PROTOBUF_TYPE_UNCONFIRMED":
      return "inspector.protobuf.errorHints.unconfirmed";
    case "PROTOBUF_DESCRIPTOR_INVALID":
      return "inspector.protobuf.errorHints.descriptorInvalid";
    case "PROTOBUF_NOT_APPLICABLE":
      return "inspector.protobuf.errorHints.notApplicable";
    case "HTTP_LAYER_UNRESOLVED":
      return "inspector.protobuf.errorHints.httpLayerUnresolved";
    case "BODY_TOO_LARGE":
      return "inspector.protobuf.errorHints.bodyTooLarge";
    case "PROTOBUF_PROTO_COMPILE_FAILED":
      return "inspector.protobuf.errorHints.protoCompileFailed";
    case "PROTOBUF_PROTO_SOURCE_INVALID":
      return "inspector.protobuf.errorHints.protoSourceInvalid";
    default:
      return undefined;
  }
}
