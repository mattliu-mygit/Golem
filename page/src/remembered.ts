import { createSignal, type Accessor } from "solid-js";

/**
 * Whether a panel is open, kept per browser under `key` ("1" open, "0" folded) and open until the
 * user folds it. Prompting Time sandboxes the page to an opaque origin, where storage throws; the
 * choice then lasts only while the page is open.
 */
export function rememberedOpen(key: string): [Accessor<boolean>, (open: boolean) => void] {
  const [open, setOpenNow] = createSignal(stored(() => globalThis.localStorage?.getItem(key)) !== "0");
  const setOpen = (next: boolean) => {
    setOpenNow(next);
    stored(() => globalThis.localStorage?.setItem(key, next ? "1" : "0"));
  };
  return [open, setOpen];
}

const stored = <T,>(use: () => T): T | undefined => {
  try {
    return use();
  } catch {
    return undefined;
  }
};
