import "@testing-library/jest-dom/vitest";
import { afterEach } from "vitest";
import { cleanup } from "./render";

// Node 25 and later define a global localStorage that is undefined without --localstorage-file,
// and it hides jsdom's; tests use jsdom's, as a browser page would.
const jsdomWindow = (globalThis as { jsdom?: { window: Window } }).jsdom?.window;
if (globalThis.localStorage === undefined && jsdomWindow) Object.defineProperty(globalThis, "localStorage", { value: jsdomWindow.localStorage, configurable: true });

afterEach(() => {
  cleanup();
  // Folded panels are kept in localStorage; each test starts with them open.
  globalThis.localStorage?.clear();
});

// jsdom has no ResizeObserver, which the package's Zag.js components observe sizes with.
globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
};
