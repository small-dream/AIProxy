import "@testing-library/jest-dom/vitest";

if (typeof globalThis.ResizeObserver === "undefined") {
  class ResizeObserverStub {
    observe(): void {}
    unobserve(): void {}
    disconnect(): void {}
  }
  globalThis.ResizeObserver = ResizeObserverStub as unknown as typeof ResizeObserver;
}

// jsdom does not implement Element.scrollTo; stub it so components that reset
// scroll position on updates remain testable.
if (typeof Element.prototype.scrollTo !== "function") {
  Element.prototype.scrollTo = function scrollTo() {};
}

// jsdom does not implement Element.scrollIntoView either; stub it so in-page
// anchor navigation in the docs viewer stays testable.
if (typeof Element.prototype.scrollIntoView !== "function") {
  Element.prototype.scrollIntoView = function scrollIntoView() {};
}

// jsdom does not implement canvas. AppProviders probes font metrics with a
// throwaway canvas in production, so provide the tiny 2D surface tests need.
if (typeof HTMLCanvasElement !== "undefined") {
  Object.defineProperty(HTMLCanvasElement.prototype, "getContext", {
    configurable: true,
    value(contextId: string) {
      if (contextId !== "2d") return null;
      return {
        font: "",
        measureText: (text: string) => ({ width: text.length * 8 }),
      };
    },
  });
}
