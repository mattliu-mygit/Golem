import { createSignal, type Accessor } from "solid-js";
import { readStorage, writeStorage } from "solid-ditto";

/** Each panel's choice while the page is open, by key, for when storage throws. */
const chosen = new Map<string, boolean>();

/**
 * Whether a panel is open, kept per browser under `key` ("1" open, "0" folded) and open until the
 * user folds it. Prompting Time sandboxes the page to an opaque origin, where storage throws; the
 * choice then lasts only while the page is open.
 */
export function rememberedOpen(key: string): [Accessor<boolean>, (open: boolean) => void] {
  const saved = readStorage(key);
  const [open, setOpenNow] = createSignal(saved === null ? (chosen.get(key) ?? true) : saved !== "0");
  const setOpen = (next: boolean) => {
    setOpenNow(next);
    chosen.set(key, next);
    writeStorage(key, next ? "1" : "0");
  };
  return [open, setOpen];
}
