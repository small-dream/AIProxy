import { createContractError, isRecord, previewContractPayload, type AppError } from "./common";
import type { HeaderEntry, SessionDetail, SessionSummary } from "./sessions";

export type BodyLayerSource = "decoded" | "identity" | "undecoded" | "unknown";
export type ProtobufPart = "request" | "response";
export type ProtobufDirection = ProtobufPart;
export type TypeResolution =
  | "confirmed"
  | "candidate"
  | "ambiguous"
  | "missingDescriptor"
  | "missingType"
  | "unsupported"
  | "unconfirmedType";
export type FrameKind = "data" | "trailer";
export type StatusState = "ok" | "error" | "absent" | "invalid";
export type TerminationTrust = "valid" | "absent" | "invalid" | "conflicting";
export type BodyAvailability = "present" | "provablyEmpty" | "bodyUnavailable";
export type ProjectionMode = "metadata" | "redacted-text" | "raw";

export type ProtobufError = {
  code: string;
  message: string;
  offset?: number;
};

export type ProtobufMethodSummary = {
  service: string;
  method: string;
  path: string;
  inputType: string;
  outputType: string;
  clientStreaming: boolean;
  serverStreaming: boolean;
};

export type ProtobufDescriptorSetSummary = {
  id: string;
  name: string;
  fileName: string;
  sha256: string;
  sizeBytes: number;
  createdAt: string;
  fileCount: number;
  messageCount: number;
  serviceCount: number;
  packageNames: string[];
  fileNames: string[];
  methods: ProtobufMethodSummary[];
};

export type ProtobufMessageTypes = {
  descriptorSetId: string;
  messageTypes: string[];
};

export type ProtobufSessionBinding = {
  sessionId: string;
  part: ProtobufPart;
  descriptorSetId: string;
  descriptorSha256: string;
  messageType: string;
  serviceName?: string;
  methodName?: string;
  confirmedAt: string;
  bindingVersion: string;
};

export type ProtobufSelection = {
  descriptorSetId?: string;
  sha256?: string;
  messageType?: string;
  service?: string;
  method?: string;
  source?: string;
};

export type ProtobufFrame = {
  index: number;
  kind: FrameKind;
  offset: number;
  length: number;
  compressed: boolean;
  decoded: unknown | null;
  error?: ProtobufError;
};

const LIVE_GRPC_ISSUES = [
  "httpEncoding",
  "invalidBase64",
  "invalidFrame",
  "truncatedFrame",
  "frameTooLarge",
] as const;
const LIVE_GRPC_MAX_FRAMES = 256;
const LIVE_GRPC_MAX_HEX_BYTES = 1024;

export type LiveGrpcFrame = Omit<ProtobufFrame, "decoded" | "error"> & {
  sequence: number;
  part: ProtobufPart;
  elapsedMs: number;
  available: boolean;
};

export type LiveGrpcSnapshot = {
  sessionId: string;
  requestCount: number;
  responseCount: number;
  droppedCount: number;
  issues: Array<{ part: ProtobufPart; reason: (typeof LIVE_GRPC_ISSUES)[number] }>;
  frames: LiveGrpcFrame[];
};

export type GetLiveGrpcFrameInput = {
  sessionId: string;
  sequence: number;
  allowUnconfirmedPreview?: boolean;
  descriptorSetId?: string;
};

export type LiveGrpcFrameDetail = {
  hex: string;
  preview?: {
    descriptorSetId: string;
    messageType: string;
    frame: ProtobufFrame;
    partial: boolean;
  };
  previewError?: string;
};

export type GrpcStatus = {
  state: StatusState;
  code?: number;
  name?: string;
  message?: string;
  rawMessage?: string;
  detailsBin?: string;
  detailsPresent?: boolean;
  detailsLength?: number;
  source?: string;
  reason?: string;
};

export type ProtobufBodyCoverageReasons = {
  captureTruncated?: boolean;
  decodeLimit?: boolean;
  outputTruncated?: boolean;
  httpLayerUnresolved?: boolean;
  decodeErrorFrames?: boolean;
  unknownFields?: boolean;
  bodyUnavailable?: boolean;
};

export type ProtobufBodyCoverage = {
  complete: boolean;
  decodedDataFrameIndexes: number[];
  reasons: ProtobufBodyCoverageReasons;
};

export type ProtobufTermination =
  | { applicability: "notApplicable" }
  | {
      applicability: "responseRpc";
      trust: TerminationTrust;
      source?: string;
      code?: number;
      reason?: string;
    };

export type ProtobufRedactionRecord = {
  path: string;
  rule: string;
  action: string;
};

export type OmittedField = {
  path: string;
  reason: string;
  count: number;
};

export type ProtobufFramingInfo = {
  kind: "grpc" | "grpcWebBinary" | "grpcWebText" | "rawProtobuf";
  offsetBasis: "body" | "decoded";
  encodingLayer: string;
  bodyLayerSource: BodyLayerSource;
  originalBodySizeBytes: number;
  decodedTransportSizeBytes: number;
};

export type ProtobufDecodeResult = {
  resolution: TypeResolution;
  selection?: ProtobufSelection;
  frames: ProtobufFrame[];
  status: GrpcStatus;
  bodyAvailability: BodyAvailability;
  bodyAvailabilityReason?: string;
  bodyCoverage: ProtobufBodyCoverage;
  termination: ProtobufTermination;
  partial: boolean;
  framing?: ProtobufFramingInfo;
  redactions?: ProtobufRedactionRecord[];
  omittedFields?: OmittedField[];
};

export type DecodeSessionProtobufInput = {
  sessionId: string;
  part: ProtobufPart;
  descriptorSetId?: string;
  messageType?: string;
  allowUnconfirmedPreview?: boolean;
};

export type ImportProtobufDescriptorSetResult = {
  descriptorSet: ProtobufDescriptorSetSummary;
  duplicate: boolean;
};

export type ConfirmProtobufSessionBindingInput = {
  sessionId: string;
  part: ProtobufPart;
  descriptorSetId: string;
  messageType: string;
  serviceName?: string;
  methodName?: string;
};

export type ProtobufSchemaComparison = {
  sameSchema: boolean;
  sameMessageType: boolean;
  sameDescriptorSet: boolean;
  sameDescriptorSha256: boolean;
  sameRpcMethod: boolean;
  differences: string[];
};

export type ProtobufComparison = {
  visibleFieldsEqual: boolean;
  coverageComplete: boolean;
  partial: boolean;
  omittedFields: OmittedField[];
  schemaComparison: ProtobufSchemaComparison;
  uncomparedFrameIndexes?: number[];
};

export type ProtobufCompareCoverage = {
  complete: boolean;
  leftComplete: boolean;
  rightComplete: boolean;
  partial: boolean;
  reasons: string[];
  uncomparedFrameIndexes: number[];
};

export type ProtobufCompareComparison = {
  visibleFieldsEqual: boolean;
  omittedFields: OmittedField[];
  partial: boolean;
};

export type SessionCompletionRecord = {
  sessionId: string;
  sequence: number;
};

const BODY_LAYER_SOURCES = new Set(["decoded", "identity", "undecoded", "unknown"]);
const RESOLUTIONS = new Set([
  "confirmed",
  "candidate",
  "ambiguous",
  "missingDescriptor",
  "missingType",
  "unsupported",
  "unconfirmedType",
]);
const FRAME_KINDS = new Set(["data", "trailer"]);
const STATUS_STATES = new Set(["ok", "error", "absent", "invalid"]);
const TERMINATION_TRUSTS = new Set(["valid", "absent", "invalid", "conflicting"]);
const BODY_AVAILABILITIES = new Set(["present", "provablyEmpty", "bodyUnavailable"]);
const PARTS = new Set(["request", "response"]);

function invalid(field: string, payload: unknown): AppError {
  return createContractError(
    "INVALID_PROTOBUF_PAYLOAD",
    `The Protobuf payload field '${field}' is missing or has an invalid type.`,
    { field, payloadPreview: previewContractPayload(payload) },
  );
}

function optionalString(value: unknown): boolean {
  return value === undefined || value === null || typeof value === "string";
}

function optionalNumber(value: unknown): boolean {
  return (
    value === undefined || value === null || (typeof value === "number" && Number.isFinite(value))
  );
}

function optionalBoolean(value: unknown): boolean {
  return value === undefined || value === null || typeof value === "boolean";
}

function isNonNegativeInteger(value: unknown): value is number {
  return typeof value === "number" && Number.isInteger(value) && value >= 0;
}

function isNonNegativeSafeInteger(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

export function isProtobufError(value: unknown): value is ProtobufError {
  return (
    isRecord(value) &&
    typeof value.code === "string" &&
    value.code.length > 0 &&
    typeof value.message === "string" &&
    optionalNumber(value.offset)
  );
}

export function isBodyLayerSource(value: unknown): value is BodyLayerSource {
  return typeof value === "string" && BODY_LAYER_SOURCES.has(value);
}

function isDescriptorSummaryShape(value: unknown): value is ProtobufDescriptorSetSummary {
  if (!isRecord(value)) return false;
  return (
    typeof value.id === "string" &&
    typeof value.name === "string" &&
    typeof value.fileName === "string" &&
    typeof value.sha256 === "string" &&
    value.sha256.length === 64 &&
    isNonNegativeInteger(value.sizeBytes) &&
    typeof value.createdAt === "string" &&
    isNonNegativeInteger(value.fileCount) &&
    isNonNegativeInteger(value.messageCount) &&
    isNonNegativeInteger(value.serviceCount) &&
    Array.isArray(value.packageNames) &&
    value.packageNames.every((item) => typeof item === "string") &&
    Array.isArray(value.fileNames) &&
    value.fileNames.every((item) => typeof item === "string") &&
    Array.isArray(value.methods) &&
    value.methods.every(
      (item) =>
        isRecord(item) &&
        typeof item.service === "string" &&
        typeof item.method === "string" &&
        typeof item.path === "string" &&
        typeof item.inputType === "string" &&
        typeof item.outputType === "string" &&
        typeof item.clientStreaming === "boolean" &&
        typeof item.serverStreaming === "boolean",
    )
  );
}

function isSessionBindingShape(value: unknown): value is ProtobufSessionBinding {
  if (!isRecord(value)) return false;
  return (
    typeof value.sessionId === "string" &&
    typeof value.part === "string" &&
    PARTS.has(value.part) &&
    typeof value.descriptorSetId === "string" &&
    typeof value.descriptorSha256 === "string" &&
    typeof value.messageType === "string" &&
    optionalString(value.serviceName) &&
    optionalString(value.methodName) &&
    typeof value.confirmedAt === "string" &&
    typeof value.bindingVersion === "string"
  );
}

function isFrameMetadata(value: Record<string, unknown>): boolean {
  return (
    isNonNegativeInteger(value.index) &&
    typeof value.kind === "string" &&
    FRAME_KINDS.has(value.kind) &&
    isNonNegativeInteger(value.offset) &&
    isNonNegativeInteger(value.length) &&
    typeof value.compressed === "boolean"
  );
}

function isFrameShape(value: unknown): value is ProtobufFrame {
  return (
    isRecord(value) &&
    isFrameMetadata(value) &&
    "decoded" in value &&
    (value.error === undefined || isProtobufError(value.error))
  );
}

// Live payloads may contain raw bytes. Keep them out of contract-error diagnostics.
export function parseLiveGrpcSnapshot(value: unknown): LiveGrpcSnapshot | null {
  if (value === null) return null;
  if (
    !isRecord(value) ||
    typeof value.sessionId !== "string" ||
    !value.sessionId ||
    !isNonNegativeSafeInteger(value.requestCount) ||
    !isNonNegativeSafeInteger(value.responseCount) ||
    !isNonNegativeSafeInteger(value.droppedCount) ||
    !Array.isArray(value.issues) ||
    !value.issues.every(
      (issue) =>
        isRecord(issue) &&
        typeof issue.part === "string" &&
        PARTS.has(issue.part) &&
        LIVE_GRPC_ISSUES.some((reason) => reason === issue.reason),
    ) ||
    !Array.isArray(value.frames) ||
    value.frames.length > LIVE_GRPC_MAX_FRAMES ||
    (value.requestCount as number) + (value.responseCount as number) > Number.MAX_SAFE_INTEGER ||
    value.droppedCount !==
      (value.requestCount as number) + (value.responseCount as number) - value.frames.length ||
    !value.frames.every(
      (frame, index, frames) =>
        isRecord(frame) &&
        isFrameMetadata(frame) &&
        isNonNegativeSafeInteger(frame.sequence) &&
        frame.sequence === (value.droppedCount as number) + index + 1 &&
        (index === 0 || frame.sequence > (frames[index - 1].sequence as number)) &&
        typeof frame.part === "string" &&
        PARTS.has(frame.part) &&
        isNonNegativeInteger(frame.elapsedMs) &&
        typeof frame.available === "boolean" &&
        !("decoded" in frame || "hex" in frame),
    )
  ) {
    throw createContractError("INVALID_PROTOBUF_PAYLOAD", "Invalid live gRPC snapshot.");
  }
  return value as LiveGrpcSnapshot;
}

export function parseLiveGrpcFrameDetail(value: unknown): LiveGrpcFrameDetail | null {
  if (value === null) return null;
  if (
    !isRecord(value) ||
    typeof value.hex !== "string" ||
    value.hex.length > LIVE_GRPC_MAX_HEX_BYTES * 2 ||
    !/^(?:[0-9a-f]{2})*$/.test(value.hex) ||
    (value.previewError !== undefined &&
      (typeof value.previewError !== "string" ||
        !value.previewError ||
        value.preview !== undefined)) ||
    (value.preview !== undefined &&
      (!isRecord(value.preview) ||
        typeof value.preview.descriptorSetId !== "string" ||
        !value.preview.descriptorSetId ||
        typeof value.preview.messageType !== "string" ||
        !value.preview.messageType ||
        typeof value.preview.partial !== "boolean" ||
        !isFrameShape(value.preview.frame)))
  ) {
    throw createContractError("INVALID_PROTOBUF_PAYLOAD", "Invalid live gRPC frame detail.");
  }
  return value as LiveGrpcFrameDetail;
}

function isStatusShape(value: unknown): value is GrpcStatus {
  if (!isRecord(value)) return false;
  return (
    typeof value.state === "string" &&
    STATUS_STATES.has(value.state) &&
    optionalNumber(value.code) &&
    optionalString(value.name) &&
    optionalString(value.message) &&
    optionalString(value.rawMessage) &&
    optionalString(value.detailsBin) &&
    optionalBoolean(value.detailsPresent) &&
    optionalNumber(value.detailsLength) &&
    optionalString(value.source) &&
    optionalString(value.reason)
  );
}

function isCoverageShape(value: unknown): value is ProtobufBodyCoverage {
  if (!isRecord(value) || typeof value.complete !== "boolean" || !isRecord(value.reasons)) {
    return false;
  }
  if (
    !Array.isArray(value.decodedDataFrameIndexes) ||
    !value.decodedDataFrameIndexes.every(isNonNegativeInteger)
  ) {
    return false;
  }
  return Object.entries(value.reasons).every(([key, flag]) => {
    if (!optionalBoolean(flag)) return false;
    return (
      key === "captureTruncated" ||
      key === "decodeLimit" ||
      key === "outputTruncated" ||
      key === "httpLayerUnresolved" ||
      key === "decodeErrorFrames" ||
      key === "unknownFields" ||
      key === "bodyUnavailable"
    );
  });
}

function isTerminationShape(value: unknown): value is ProtobufTermination {
  if (!isRecord(value)) return false;
  if (value.applicability === "notApplicable") {
    return !("trust" in value);
  }
  return (
    value.applicability === "responseRpc" &&
    typeof value.trust === "string" &&
    TERMINATION_TRUSTS.has(value.trust) &&
    optionalString(value.source) &&
    optionalNumber(value.code) &&
    optionalString(value.reason) &&
    !("trust" in value && value.trust === undefined)
  );
}

export function isProtobufDecodeResult(value: unknown): value is ProtobufDecodeResult {
  if (!isRecord(value)) return false;
  if (typeof value.resolution !== "string" || !RESOLUTIONS.has(value.resolution)) {
    return false;
  }
  if (value.selection !== undefined) {
    if (!isRecord(value.selection)) return false;
    if (
      !optionalString(value.selection.descriptorSetId) ||
      !optionalString(value.selection.sha256) ||
      !optionalString(value.selection.messageType) ||
      !optionalString(value.selection.service) ||
      !optionalString(value.selection.method) ||
      !optionalString(value.selection.source)
    ) {
      return false;
    }
  }
  if (!Array.isArray(value.frames) || !value.frames.every(isFrameShape)) return false;
  if (!isStatusShape(value.status)) return false;
  if (
    typeof value.bodyAvailability !== "string" ||
    !BODY_AVAILABILITIES.has(value.bodyAvailability)
  ) {
    return false;
  }
  if (!optionalString(value.bodyAvailabilityReason)) return false;
  if (!isCoverageShape(value.bodyCoverage)) return false;
  if (!isTerminationShape(value.termination)) return false;
  if (typeof value.partial !== "boolean") return false;
  if (value.framing !== undefined) {
    if (!isRecord(value.framing)) return false;
    if (
      !["grpc", "grpcWebBinary", "grpcWebText", "rawProtobuf"].includes(
        value.framing.kind as string,
      ) ||
      !["body", "decoded"].includes(value.framing.offsetBasis as string) ||
      typeof value.framing.encodingLayer !== "string" ||
      !isBodyLayerSource(value.framing.bodyLayerSource) ||
      !isNonNegativeInteger(value.framing.originalBodySizeBytes) ||
      !isNonNegativeInteger(value.framing.decodedTransportSizeBytes)
    ) {
      return false;
    }
  }
  if (value.redactions !== undefined) {
    if (
      !Array.isArray(value.redactions) ||
      !value.redactions.every(
        (item) =>
          isRecord(item) &&
          typeof item.path === "string" &&
          typeof item.rule === "string" &&
          typeof item.action === "string",
      )
    ) {
      return false;
    }
  }
  if (value.omittedFields !== undefined) {
    if (
      !Array.isArray(value.omittedFields) ||
      !value.omittedFields.every(
        (item) =>
          isRecord(item) &&
          typeof item.path === "string" &&
          typeof item.reason === "string" &&
          isNonNegativeInteger(item.count),
      )
    ) {
      return false;
    }
  }
  return true;
}

export function parseProtobufDecodeResult(value: unknown): ProtobufDecodeResult {
  if (!isProtobufDecodeResult(value)) throw invalid("result", value);
  return value;
}

export function parseProtobufDescriptorSetSummaries(
  value: unknown,
): ProtobufDescriptorSetSummary[] {
  if (!Array.isArray(value) || !value.every(isDescriptorSummaryShape)) {
    throw invalid("descriptorSets", value);
  }
  return value;
}

export function parseImportProtobufDescriptorSetResult(
  value: unknown,
): ImportProtobufDescriptorSetResult {
  if (
    !isRecord(value) ||
    !isDescriptorSummaryShape(value.descriptorSet) ||
    typeof value.duplicate !== "boolean"
  ) {
    throw invalid("importResult", value);
  }
  return value as ImportProtobufDescriptorSetResult;
}

export function parseProtobufMessageTypes(value: unknown): ProtobufMessageTypes {
  if (
    !isRecord(value) ||
    typeof value.descriptorSetId !== "string" ||
    !Array.isArray(value.messageTypes) ||
    !value.messageTypes.every((item) => typeof item === "string")
  ) {
    throw invalid("messageTypes", value);
  }
  return value as ProtobufMessageTypes;
}

export function parseProtobufSessionBindings(value: unknown): ProtobufSessionBinding[] {
  if (!Array.isArray(value) || !value.every(isSessionBindingShape)) {
    throw invalid("sessionBindings", value);
  }
  return value;
}

export function parseProtobufSessionBinding(value: unknown): ProtobufSessionBinding {
  if (!isSessionBindingShape(value)) throw invalid("sessionBinding", value);
  return value;
}

export function parseSessionCompletionRecords(value: unknown): SessionCompletionRecord[] {
  if (
    !Array.isArray(value) ||
    !value.every(
      (item) =>
        isRecord(item) && typeof item.sessionId === "string" && isNonNegativeInteger(item.sequence),
    )
  ) {
    throw invalid("sessionCompletions", value);
  }
  return value as SessionCompletionRecord[];
}

export function parseSessionCompletionRecord(value: unknown): SessionCompletionRecord {
  if (
    !isRecord(value) ||
    typeof value.sessionId !== "string" ||
    !isNonNegativeInteger(value.sequence)
  ) {
    throw invalid("sessionCompletion", value);
  }
  return value as SessionCompletionRecord;
}

function firstHeader(headers: HeaderEntry[] | undefined, name: string): string | undefined {
  return headers?.find((header) => header.name.toLowerCase() === name.toLowerCase())?.value;
}

function mimeOf(detail: SessionDetail | undefined, summary: SessionSummary): string {
  return (
    detail?.responseBody?.mimeType ??
    firstHeader(detail?.responseHeaders, "content-type") ??
    summary.responseMimeType ??
    ""
  ).toLowerCase();
}

export function isProtobufMimeType(value: string | undefined): boolean {
  if (!value) return false;
  const mime = value.split(";")[0]?.trim().toLowerCase() ?? "";
  return (
    mime === "application/grpc" ||
    mime === "application/grpc+proto" ||
    mime === "application/grpc-web" ||
    mime === "application/grpc-web+proto" ||
    mime === "application/grpc-web-text" ||
    mime === "application/grpc-web-text+proto" ||
    mime === "application/x-protobuf" ||
    mime === "application/protobuf" ||
    mime === "application/vnd.google.protobuf"
  );
}

/** Shared session classifier used by Inspector and export consumers. */
export function isProtobufSession(summary: SessionSummary, detail?: SessionDetail): boolean {
  if (
    summary.applicationProtocol === "grpc" ||
    summary.applicationProtocol === "grpc-web" ||
    summary.protocol === "grpc" ||
    summary.protocol === "grpc-web"
  ) {
    return true;
  }
  if (isProtobufMimeType(mimeOf(detail, summary))) return true;
  const requestType = firstHeader(detail?.requestHeaders, "content-type") ?? "";
  return isProtobufMimeType(requestType);
}

export function isGrpcWebSession(summary: SessionSummary, detail?: SessionDetail): boolean {
  const mime = mimeOf(detail, summary);
  return (
    summary.applicationProtocol === "grpc-web" ||
    summary.protocol === "grpc-web" ||
    mime.includes("grpc-web")
  );
}

export function protobufResponseHeaders(detail: SessionDetail | undefined): HeaderEntry[] {
  return detail?.responseHeaders ?? [];
}

export function grpcRequestPath(summary: SessionSummary): string | undefined {
  const path = summary.path?.trim();
  if (!path) return undefined;
  return path.startsWith("/") ? path : `/${path}`;
}
