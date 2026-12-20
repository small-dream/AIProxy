import type { ProtobufPart } from "@aiproxy/shared-types";

export const PROTOBUF_DESCRIPTOR_SETS_QUERY_KEY = "protobuf-descriptor-sets";
export const PROTOBUF_SESSION_BINDINGS_QUERY_KEY = "protobuf-session-bindings";
export const PROTOBUF_MESSAGE_TYPES_QUERY_KEY = "protobuf-message-types";
export const PROTOBUF_DECODE_QUERY_KEY = "protobuf-decode";

export type ProtobufDecodeQueryKeyInput = {
  sessionId: string | null;
  part: ProtobufPart | null;
  descriptorSetId: string | null;
  messageType: string | null;
  allowUnconfirmedPreview: boolean;
  bindingVersion: string;
  descriptorListVersion: number;
  completionVersion: number;
};

/**
 * Every input that can change a decode result is part of the key: session,
 * direction, explicit selection, preview mode, binding version, descriptor
 * list version, and the authoritative completion sequence. Fast candidate
 * switches therefore live in separate cache entries and stale responses never
 * overwrite the current selection.
 */
export function buildProtobufDecodeQueryKey(input: ProtobufDecodeQueryKeyInput) {
  return [
    PROTOBUF_DECODE_QUERY_KEY,
    input.sessionId,
    input.part,
    input.descriptorSetId,
    input.messageType,
    input.allowUnconfirmedPreview,
    input.bindingVersion,
    input.descriptorListVersion,
    input.completionVersion,
  ] as const;
}

export function buildProtobufDescriptorSetsQueryKey(descriptorListVersion: number) {
  return [PROTOBUF_DESCRIPTOR_SETS_QUERY_KEY, descriptorListVersion] as const;
}

export function buildProtobufSessionBindingsQueryKey(
  sessionId: string | undefined,
  descriptorListVersion: number,
  bindingVersion: number,
) {
  return [
    PROTOBUF_SESSION_BINDINGS_QUERY_KEY,
    sessionId ?? "all",
    descriptorListVersion,
    bindingVersion,
  ] as const;
}

export function buildProtobufMessageTypesQueryKey(
  descriptorSetId: string | undefined,
  descriptorListVersion: number,
) {
  return [
    PROTOBUF_MESSAGE_TYPES_QUERY_KEY,
    descriptorSetId ?? "none",
    descriptorListVersion,
  ] as const;
}
