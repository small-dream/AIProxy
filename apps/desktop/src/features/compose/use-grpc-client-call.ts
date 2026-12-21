import { useCallback, useEffect, useRef, useState } from "react";

import {
  coerceAppError,
  type GrpcClientEvent,
  type ProtobufMethodSummary,
  type StartGrpcClientCallInput,
} from "@aiproxy/shared-types";

import {
  cancelGrpcClientCall,
  halfCloseGrpcClientCall,
  sendGrpcClientMessage,
  startGrpcClientCall,
} from "@/services/commands";
import { onGrpcClientEvent } from "@/services/events";
import { logDevWarn } from "@/services/logger/dev-logger";

import {
  createGrpcClientCallView,
  markGrpcRequestClosed,
  mergeGrpcClientEvent,
  type GrpcClientCallView,
} from "./grpc-client-call";

function cancelDetachedCall(callId: string) {
  void cancelGrpcClientCall({ callId }).catch((error: unknown) => {
    logDevWarn("ui.compose", "detached_grpc_cancel_failed", { code: coerceAppError(error).code });
  });
}

export function useGrpcClientCall() {
  const [call, setCall] = useState<GrpcClientCallView | null>(null);
  const [listenerReady, setListenerReady] = useState(false);
  const [commandError, setCommandError] = useState<string | null>(null);
  const activeCallId = useRef<string | null>(null);
  const pendingCall = useRef<GrpcClientCallView | null>(null);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void onGrpcClientEvent((event: GrpcClientEvent) => {
      if (disposed) return;
      if (!activeCallId.current) {
        // A delayed event can fill a gap in the displayed result. It cannot
        // reopen the call or append anything beyond its terminal sequence.
        setCall((current) =>
          current?.finished &&
          current.callId === event.callId &&
          event.sequence < current.finished.sequence
            ? mergeGrpcClientEvent(current, event)
            : current,
        );
        return;
      }
      if (event.callId !== activeCallId.current) return;
      if (pendingCall.current) {
        pendingCall.current = mergeGrpcClientEvent(pendingCall.current, event);
        return;
      }
      if (event.kind === "finished") activeCallId.current = null;
      setCall((current) =>
        current && current.callId === event.callId ? mergeGrpcClientEvent(current, event) : current,
      );
    })
      .then((cleanup) => {
        if (disposed) cleanup();
        else {
          unlisten = cleanup;
          setListenerReady(true);
        }
      })
      .catch((error: unknown) => {
        if (!disposed) setCommandError(coerceAppError(error).message);
      });
    return () => {
      disposed = true;
      unlisten?.();
      const callId = activeCallId.current;
      activeCallId.current = null;
      pendingCall.current = null;
      if (callId) cancelDetachedCall(callId);
    };
  }, []);

  const startCall = useCallback(
    async (input: StartGrpcClientCallInput, method: ProtobufMethodSummary): Promise<boolean> => {
      if (activeCallId.current) return false;
      setCommandError(null);
      activeCallId.current = input.callId;
      // Early events share the visible history limits, even if the command
      // response is delayed behind a burst of streaming messages.
      pendingCall.current = createGrpcClientCallView({ ...method, callId: input.callId });
      try {
        const started = await startGrpcClientCall(input);
        const pending = pendingCall.current;
        if (activeCallId.current !== input.callId || !pending) {
          // The first cancellation may have reached native code before start.
          cancelDetachedCall(started.callId);
          return false;
        }
        pendingCall.current = null;
        setCall({ ...pending, started, requestOpen: started.clientStreaming && !pending.ended });
        if (pending.ended) activeCallId.current = null;
        return true;
      } catch (error) {
        if (activeCallId.current !== input.callId) return false;
        activeCallId.current = null;
        pendingCall.current = null;
        setCommandError(coerceAppError(error).message);
        return false;
      }
    },
    [],
  );

  const sendMessage = useCallback(async (messageJson: string): Promise<boolean> => {
    const callId = activeCallId.current;
    if (!callId) return false;
    setCommandError(null);
    try {
      await sendGrpcClientMessage({ callId, messageJson });
      return true;
    } catch (error) {
      setCommandError(coerceAppError(error).message);
      return false;
    }
  }, []);

  const halfClose = useCallback(async (): Promise<boolean> => {
    const callId = activeCallId.current;
    if (!callId) return false;
    setCommandError(null);
    try {
      const closed = await halfCloseGrpcClientCall({ callId });
      if (closed) {
        setCall((current) => (current ? markGrpcRequestClosed(current) : current));
      }
      return closed;
    } catch (error) {
      setCommandError(coerceAppError(error).message);
      return false;
    }
  }, []);

  const cancelCall = useCallback(async (): Promise<boolean> => {
    const callId = activeCallId.current;
    if (!callId) return false;
    setCommandError(null);
    try {
      const cancelled = await cancelGrpcClientCall({ callId });
      if (cancelled) {
        setCall((current) => (current ? markGrpcRequestClosed(current) : current));
      }
      return cancelled;
    } catch (error) {
      setCommandError(coerceAppError(error).message);
      return false;
    }
  }, []);

  return {
    call,
    listenerReady,
    commandError,
    startCall,
    sendMessage,
    halfClose,
    cancelCall,
  };
}
