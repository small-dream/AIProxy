import { describe, expect, it } from "vitest";

import wsConnectionStatusFixture from "./contract-fixtures/ws-connection-status.json";
import wsMessageFixture from "./contract-fixtures/ws-message.json";
import {
  isWsConnectionStatusEvent,
  isWsMessage,
  parseWsConnectionStatusEvent,
  parseWsConnectionStatusValue,
  parseWsMessage,
  parseWsMessages,
} from "./index";

function thrown(run: () => unknown): { code?: string } {
  try {
    run();
  } catch (error) {
    return error as { code?: string };
  }
  throw new Error("expected the parser to throw");
}

describe("WsMessage runtime guard", () => {
  it("accepts the Rust payload and binary frames with payloadText: null", () => {
    expect(isWsMessage(wsMessageFixture)).toBe(true);
    expect(isWsMessage({ ...wsMessageFixture, payloadText: null })).toBe(true);
    expect(isWsMessage({ ...wsMessageFixture, payloadText: undefined })).toBe(true);
    const withoutPayload = { ...wsMessageFixture } as unknown as Record<string, unknown>;
    delete withoutPayload.payloadText;
    expect(isWsMessage(withoutPayload)).toBe(true);
  });

  it("normalizes payloadText: null/omitted away instead of exposing it to the UI", () => {
    expect(parseWsMessage(wsMessageFixture)).toEqual(wsMessageFixture);
    const binary = parseWsMessage({ ...wsMessageFixture, payloadText: null });
    expect(binary).not.toBeNull();
    expect(binary).not.toHaveProperty("payloadText");
    const parsed = parseWsMessages([{ ...wsMessageFixture, payloadText: null }]);
    expect(parsed[0]).not.toHaveProperty("payloadText");
    expect(parsed[0]?.opcode).toBe("text");
  });

  it.each([
    ["unknown opcode", { ...wsMessageFixture, opcode: "unknown" }],
    ["unknown direction", { ...wsMessageFixture, direction: "upstream" }],
    ["empty id", { ...wsMessageFixture, id: "" }],
    ["empty sessionId", { ...wsMessageFixture, sessionId: "" }],
    ["empty timestamp", { ...wsMessageFixture, timestamp: "" }],
    ["string payloadSize", { ...wsMessageFixture, payloadSize: "15" }],
    ["negative payloadSize", { ...wsMessageFixture, payloadSize: -1 }],
    ["fractional payloadSize", { ...wsMessageFixture, payloadSize: 15.5 }],
    ["non-finite payloadSize", { ...wsMessageFixture, payloadSize: Number.POSITIVE_INFINITY }],
    ["string fin", { ...wsMessageFixture, fin: "yes" }],
    ["numeric truncated", { ...wsMessageFixture, truncated: 0 }],
    ["numeric payloadText", { ...wsMessageFixture, payloadText: 42 }],
    ["null payload", null],
    ["array payload", []],
  ])("rejects %s", (_label, candidate) => {
    expect(isWsMessage(candidate)).toBe(false);
    expect(parseWsMessage(candidate)).toBeNull();
  });

  it("keeps parseWsMessages batch errors structured but tightens entry validation", () => {
    const error = thrown(() => parseWsMessages([wsMessageFixture, { id: "broken" }]));
    expect(error.code).toBe("INVALID_WS_MESSAGES");
    const badOpcode = thrown(() => parseWsMessages([{ ...wsMessageFixture, opcode: "reserved" }]));
    expect(badOpcode.code).toBe("INVALID_WS_MESSAGES");
  });
});

describe("WS connection status runtime guards", () => {
  it("parses active/closed events and command results", () => {
    expect(isWsConnectionStatusEvent(wsConnectionStatusFixture)).toBe(true);
    expect(parseWsConnectionStatusEvent(wsConnectionStatusFixture)).toEqual(
      wsConnectionStatusFixture,
    );
    expect(parseWsConnectionStatusEvent({ sessionId: "s2", status: "closed" })).toEqual({
      sessionId: "s2",
      status: "closed",
    });
    expect(parseWsConnectionStatusValue({ status: "active" })).toBe("active");
    expect(parseWsConnectionStatusValue({ status: "closed" })).toBe("closed");
  });

  it("skips malformed event payloads instead of letting them reach the UI", () => {
    for (const candidate of [
      null,
      "active",
      {},
      { sessionId: "s1", status: "open" },
      { sessionId: "", status: "active" },
      { sessionId: 7, status: "active" },
    ]) {
      expect(isWsConnectionStatusEvent(candidate)).toBe(false);
      expect(parseWsConnectionStatusEvent(candidate)).toBeNull();
    }
  });

  it("rejects malformed command results with a structured error", () => {
    for (const candidate of [{ status: "open" }, { sessionId: "s1" }, "active", null]) {
      expect(thrown(() => parseWsConnectionStatusValue(candidate)).code).toBe(
        "INVALID_WS_CONNECTION_STATUS",
      );
    }
  });
});
