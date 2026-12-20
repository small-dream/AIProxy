import { useMutation, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import {
  type ConfirmProtobufSessionBindingInput,
  type DecodeSessionProtobufInput,
  type GetLiveGrpcFrameInput,
  type ImportProtobufDescriptorSetResult,
  type ProtobufDecodeResult,
  type ProtobufDescriptorSetSummary,
  type ProtobufMessageTypes,
  type ProtobufPart,
  type ProtobufSessionBinding,
} from "@aiproxy/shared-types";
import { useMemo } from "react";

import {
  AppCommandError,
  confirmProtobufSessionBinding,
  decodeSessionProtobuf,
  deleteProtobufDescriptorSet,
  deleteProtobufSessionBinding,
  getLiveGrpcFrame,
  importProtobufDescriptorSet,
  importProtobufProtoFile,
  listLiveGrpcFrames,
  listProtobufDescriptorSets,
  listProtobufMessageTypes,
  listProtobufSessionBindings,
} from "@/services/commands";

import {
  buildProtobufDecodeQueryKey,
  buildProtobufDescriptorSetsQueryKey,
  buildProtobufMessageTypesQueryKey,
  buildProtobufSessionBindingsQueryKey,
  PROTOBUF_DECODE_QUERY_KEY,
  PROTOBUF_DESCRIPTOR_SETS_QUERY_KEY,
  PROTOBUF_MESSAGE_TYPES_QUERY_KEY,
  PROTOBUF_SESSION_BINDINGS_QUERY_KEY,
} from "./protobuf-query-keys";
import { useProtobufQueryVersionStore } from "./protobuf-version.store";
import { useSessionCompletionSequence } from "./use-session-completion";

export type ProtobufDecodeParams = {
  sessionId: string;
  part: ProtobufPart;
  descriptorSetId?: string;
  messageType?: string;
  allowUnconfirmedPreview?: boolean;
};

export type ProtobufDecodeQueryOptions = {
  enabled?: boolean;
};

const LIVE_GRPC_REFRESH_MS = 350;

export function useLiveGrpcFrames(sessionId: string, paused: boolean) {
  return useQuery({
    enabled: !paused,
    gcTime: 0,
    meta: { suppressGlobalErrorNotification: true },
    queryFn: () => listLiveGrpcFrames(sessionId),
    queryKey: ["live-grpc-frames", sessionId],
    refetchInterval: (query) => (query.state.status === "error" ? false : LIVE_GRPC_REFRESH_MS),
    retry: false,
    staleTime: 0,
  });
}

export function useLiveGrpcFrame(input: GetLiveGrpcFrameInput) {
  const descriptorVersion = useProtobufQueryVersionStore((state) => state.descriptorVersion);
  return useQuery({
    gcTime: 0,
    meta: { suppressGlobalErrorNotification: true },
    queryFn: () => getLiveGrpcFrame(input),
    queryKey: ["live-grpc-frame", input, input.allowUnconfirmedPreview ? descriptorVersion : null],
    retry: false,
    staleTime: Infinity,
  });
}

export function useProtobufDescriptorSets() {
  const descriptorVersion = useProtobufQueryVersionStore((state) => state.descriptorVersion);

  return useQuery<ProtobufDescriptorSetSummary[]>({
    queryFn: listProtobufDescriptorSets,
    queryKey: buildProtobufDescriptorSetsQueryKey(descriptorVersion),
    retry: false,
  });
}

export function useProtobufSessionBindings(sessionId: string | undefined) {
  const descriptorVersion = useProtobufQueryVersionStore((state) => state.descriptorVersion);
  const bindingVersion = useProtobufQueryVersionStore((state) => state.bindingVersion);

  return useQuery<ProtobufSessionBinding[]>({
    enabled: Boolean(sessionId),
    queryFn: () => listProtobufSessionBindings(sessionId),
    queryKey: buildProtobufSessionBindingsQueryKey(sessionId, descriptorVersion, bindingVersion),
    retry: false,
  });
}

export function useProtobufMessageTypes(descriptorSetId: string | undefined) {
  const descriptorVersion = useProtobufQueryVersionStore((state) => state.descriptorVersion);

  return useQuery<ProtobufMessageTypes>({
    enabled: Boolean(descriptorSetId),
    queryFn: () => listProtobufMessageTypes(descriptorSetId as string),
    queryKey: buildProtobufMessageTypesQueryKey(descriptorSetId, descriptorVersion),
    retry: false,
  });
}

function removeBindingsFromCache(
  queryClient: QueryClient,
  predicate: (binding: ProtobufSessionBinding) => boolean,
): void {
  queryClient.setQueriesData<ProtobufSessionBinding[]>(
    { queryKey: [PROTOBUF_SESSION_BINDINGS_QUERY_KEY] },
    (current) => {
      if (!Array.isArray(current)) return current;
      const next = current.filter((binding) => !predicate(binding));
      return next.length === current.length ? current : next;
    },
  );
}

function upsertBindingInCache(queryClient: QueryClient, binding: ProtobufSessionBinding): void {
  queryClient.setQueriesData<ProtobufSessionBinding[]>(
    { queryKey: [PROTOBUF_SESSION_BINDINGS_QUERY_KEY, binding.sessionId] },
    (current) => {
      const list = Array.isArray(current) ? current : [];
      return [...list.filter((entry) => entry.part !== binding.part), binding];
    },
  );
}

export function useImportProtobufDescriptorSet() {
  const queryClient = useQueryClient();
  const bumpDescriptorVersion = useProtobufQueryVersionStore(
    (state) => state.bumpDescriptorVersion,
  );

  return useMutation<ImportProtobufDescriptorSetResult | null, unknown, void>({
    mutationFn: importProtobufDescriptorSet,
    meta: { suppressGlobalErrorNotification: true },
    onSuccess: (result) => {
      if (result === null) return;
      bumpDescriptorVersion();
      void queryClient.invalidateQueries({ queryKey: [PROTOBUF_DESCRIPTOR_SETS_QUERY_KEY] });
      void queryClient.invalidateQueries({ queryKey: [PROTOBUF_MESSAGE_TYPES_QUERY_KEY] });
    },
  });
}

export function useImportProtobufProtoSource() {
  const queryClient = useQueryClient();
  const bumpDescriptorVersion = useProtobufQueryVersionStore(
    (state) => state.bumpDescriptorVersion,
  );

  return useMutation<ImportProtobufDescriptorSetResult | null, unknown, void>({
    mutationFn: importProtobufProtoFile,
    meta: { suppressGlobalErrorNotification: true },
    onSuccess: (result) => {
      if (result === null) return;
      bumpDescriptorVersion();
      void queryClient.invalidateQueries({ queryKey: [PROTOBUF_DESCRIPTOR_SETS_QUERY_KEY] });
      void queryClient.invalidateQueries({ queryKey: [PROTOBUF_MESSAGE_TYPES_QUERY_KEY] });
    },
  });
}

export function useDeleteProtobufDescriptorSet() {
  const queryClient = useQueryClient();
  const bumpDescriptorVersion = useProtobufQueryVersionStore(
    (state) => state.bumpDescriptorVersion,
  );
  const bumpBindingVersion = useProtobufQueryVersionStore((state) => state.bumpBindingVersion);

  return useMutation<boolean, unknown, string>({
    mutationFn: deleteProtobufDescriptorSet,
    meta: { suppressGlobalErrorNotification: true },
    onSuccess: (deleted, descriptorSetId) => {
      if (!deleted) return;
      removeBindingsFromCache(
        queryClient,
        (binding) => binding.descriptorSetId === descriptorSetId,
      );
      bumpDescriptorVersion();
      bumpBindingVersion();
      void queryClient.invalidateQueries({ queryKey: [PROTOBUF_DESCRIPTOR_SETS_QUERY_KEY] });
      void queryClient.invalidateQueries({ queryKey: [PROTOBUF_MESSAGE_TYPES_QUERY_KEY] });
      void queryClient.invalidateQueries({ queryKey: [PROTOBUF_SESSION_BINDINGS_QUERY_KEY] });
      void queryClient.invalidateQueries({ queryKey: [PROTOBUF_DECODE_QUERY_KEY] });
    },
  });
}

export function useConfirmProtobufSessionBinding() {
  const queryClient = useQueryClient();
  const bumpBindingVersion = useProtobufQueryVersionStore((state) => state.bumpBindingVersion);

  return useMutation<ProtobufSessionBinding, unknown, ConfirmProtobufSessionBindingInput>({
    mutationFn: confirmProtobufSessionBinding,
    meta: { suppressGlobalErrorNotification: true },
    onSuccess: (binding) => {
      upsertBindingInCache(queryClient, binding);
      bumpBindingVersion();
      void queryClient.invalidateQueries({
        queryKey: [PROTOBUF_SESSION_BINDINGS_QUERY_KEY, binding.sessionId],
      });
      void queryClient.invalidateQueries({ queryKey: [PROTOBUF_DECODE_QUERY_KEY] });
    },
  });
}

export function useDeleteProtobufSessionBinding() {
  const queryClient = useQueryClient();
  const bumpBindingVersion = useProtobufQueryVersionStore((state) => state.bumpBindingVersion);

  return useMutation<boolean, unknown, { sessionId: string; part: ProtobufPart }>({
    mutationFn: deleteProtobufSessionBinding,
    meta: { suppressGlobalErrorNotification: true },
    onSuccess: (deleted, variables) => {
      if (!deleted) return;
      removeBindingsFromCache(
        queryClient,
        (binding) => binding.sessionId === variables.sessionId && binding.part === variables.part,
      );
      bumpBindingVersion();
      void queryClient.invalidateQueries({
        queryKey: [PROTOBUF_SESSION_BINDINGS_QUERY_KEY, variables.sessionId],
      });
      void queryClient.invalidateQueries({ queryKey: [PROTOBUF_DECODE_QUERY_KEY] });
    },
  });
}

/**
 * Decodes one direction of a completed session.
 *
 * The query only runs when the session has an authoritative completion record
 * AND either a confirmed binding exists or an explicit unconfirmed preview was
 * requested. Every decode input and invalidation epoch is part of the key, so
 * switching candidates creates a separate cache entry rather than reusing the
 * previous candidate's result.
 */
export function useProtobufDecodeQuery(
  params: ProtobufDecodeParams | null,
  options?: ProtobufDecodeQueryOptions,
) {
  const sessionId = params?.sessionId;
  const part = params?.part ?? null;
  const descriptorSetId = params?.descriptorSetId;
  const messageType = params?.messageType;
  const allowUnconfirmedPreview = params?.allowUnconfirmedPreview === true;

  const completionSequence = useSessionCompletionSequence(sessionId);
  const completed = completionSequence !== undefined;
  const descriptorVersion = useProtobufQueryVersionStore((state) => state.descriptorVersion);
  const localBindingVersion = useProtobufQueryVersionStore((state) => state.bindingVersion);
  const bindingsQuery = useProtobufSessionBindings(sessionId);
  const binding = part ? bindingsQuery.data?.find((entry) => entry.part === part) : undefined;
  const hasConfirmedBinding = Boolean(binding);

  const bindingVersion = `${localBindingVersion}:${binding?.bindingVersion ?? "none"}`;
  const completionVersion = completionSequence ?? 0;
  const enabled =
    params !== null &&
    options?.enabled !== false &&
    completed &&
    (hasConfirmedBinding || allowUnconfirmedPreview);

  const decodeInput = useMemo<DecodeSessionProtobufInput | null>(() => {
    if (!params) return null;
    return {
      sessionId: params.sessionId,
      part: params.part,
      ...(params.descriptorSetId ? { descriptorSetId: params.descriptorSetId } : {}),
      ...(params.messageType ? { messageType: params.messageType } : {}),
      ...(params.allowUnconfirmedPreview ? { allowUnconfirmedPreview: true } : {}),
    };
  }, [params]);

  return useQuery<ProtobufDecodeResult>({
    enabled,
    queryFn: () => {
      if (!decodeInput) {
        throw new AppCommandError(
          "PROTOBUF_DECODE_UNAVAILABLE",
          "Protobuf decode parameters are not available.",
        );
      }
      return decodeSessionProtobuf(decodeInput);
    },
    queryKey: buildProtobufDecodeQueryKey({
      allowUnconfirmedPreview,
      bindingVersion,
      completionVersion,
      descriptorListVersion: descriptorVersion,
      descriptorSetId: descriptorSetId ?? null,
      messageType: messageType ?? null,
      part,
      sessionId: sessionId ?? null,
    }),
    retry: false,
  });
}
