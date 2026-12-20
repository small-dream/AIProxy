import { useCallback, useEffect, useRef, useState } from "react";

import {
  coerceAppError,
  type GrpcClientEvent,
  type StartGrpcClientCallInput,
} from "@aiproxy/shared-types";

import {
  cancelGrpcClientCall,
  halfCloseGrpcClientCall,
  sendGrpcClientMessage,
  startGrpcClientCall,
} from "@/services/commands";
import { onGrpcClientEvent } from "@/services/events";

import {
  createGrpcClientCallView,
  markGrpcRequestClosed,
  mergeGrpcClientEvent,
  type GrpcClientCallView,
} from "./grpc-client-call";

export function useGrpcClientCall() {
  const [call, setCall] = useState<GrpcClientCallView | null>(null);
  const [listenerReady, setListenerReady] = useState(false);
  const [commandError, setCommandError] = useState<string | null>(null);
  const activeCallId = useRef<string | null>(null);
  const callReady = useRef(false);
  const pendingEvents = useRef<GrpcClientEvent[]>([]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void onGrpcClientEvent((event: GrpcClientEvent) => {
      if (event.callId !== activeCallId.current) return;
      if (!callReady.current) {
        pendingEvents.current.push(event);
        return;
      }
      if (event.kind === "finished") activeCallId.current = null;
      setCall((current) =>
        current && current.callId === event.callId ? mergeGrpcClientEvent(current, event) : current,
      );
    }).then((cleanup) => {
      if (disposed) cleanup();
      else {
        unlisten = cleanup;
        setListenerReady(true);
      }
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  useEffect(
    () => () => {
      const callId = activeCallId.current;
      activeCallId.current = null;
      if (callId) void cancelGrpcClientCall({ callId }).catch(() => undefined);
    },
    [],
  );

  const startCall = useCallback(async (input: StartGrpcClientCallInput): Promise<boolean> => {
    setCommandError(null);
    activeCallId.current = input.callId;
    callReady.current = false;
    pendingEvents.current = [];
    try {
      const started = await startGrpcClientCall(input);
      let next = createGrpcClientCallView(started);
      for (const event of pendingEvents.current) {
        next = mergeGrpcClientEvent(next, event);
      }
      pendingEvents.current = [];
      setCall(next);
      callReady.current = true;
      if (next.ended) activeCallId.current = null;
      return true;
    } catch (error) {
      activeCallId.current = null;
      pendingEvents.current = [];
      setCommandError(coerceAppError(error).message);
      return false;
    }
  }, []);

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
