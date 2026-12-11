import "@testing-library/jest-dom/vitest";
import { afterEach } from "vitest";
import { cleanup } from "./render";

// Node 25 and later define a global localStorage that is undefined without --localstorage-file,
// and it hides jsdom's; tests use jsdom's, as a browser page would.
const jsdomWindow = (globalThis as { jsdom?: { window: Window } }).jsdom?.window;
if (globalThis.localStorage === undefined && jsdomWindow) Object.defineProperty(globalThis, "localStorage", { value: jsdomWindow.localStorage, configurable: true });

// Solid's dev build warns with STRICT_READ_UNTRACKED when a component reads a reactive value
// outside JSX, a memo, or an effect, which then never updates. A deliberate one-time read says so
// with untrack(...), so a test that draws such a read fails.
const untrackedReads: string[] = [];
for (const level of ["warn", "error"] as const) {
  const write = console[level].bind(console);
  console[level] = (...args: unknown[]) => {
    if (typeof args[0] === "string" && args[0].startsWith("[STRICT_READ_UNTRACKED] Reactive value")) untrackedReads.push(args[0]);
    write(...args);
  };
}

afterEach(() => {
  cleanup();
  // Folded panels are kept in localStorage; each test starts with them open.
  globalThis.localStorage?.clear();
  const reads = untrackedReads.splice(0);
  if (reads.length) throw new Error(`Solid warned about ${reads.length} untracked reads, the first: ${reads[0]}`);
});

// jsdom has no ResizeObserver, which the package's Zag.js components observe sizes with.
globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
};
