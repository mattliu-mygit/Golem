import { createSignal, For, onSettled, Show } from "solid-js";

// Prototype only: how the chat page lays out the chat and its experiment, kept in the page's URL
// as ?layout=A, B, C, or D, and a dev-only switcher that opens on click. Delete with the layouts
// not chosen.

export type Layout = "A" | "B" | "C" | "D";

export const LAYOUTS: Record<Layout, { name: string; about: string }> = {
  A: { name: "Two panels", about: "chat on the left, the experiment on the right, a bar between to resize" },
  B: { name: "Chat with a side panel", about: "chat centered; the experiment opens on the right and folds to a rail" },
  C: { name: "All in the chat", about: "experiments as cards in the conversation; Open shows one over the chat" },
  D: { name: "Chat | Experiment", about: "one panel with two views in a switch, each full width" },
};

const isLayout = (value: string | null): value is Layout => value === "A" || value === "B" || value === "C" || value === "D";

function readLayout(): Layout {
  try {
    const asked = new URLSearchParams(globalThis.location?.search ?? "").get("layout");
    return isLayout(asked) ? asked : "A";
  } catch {
    return "A";
  }
}

const [layout, setLayoutNow] = createSignal<Layout>(readLayout());
export { layout };

/** Shows layout `next` and writes it in the URL, so a reload keeps it. The dev host's frame has its
 * own URL, so the page also tells the dev host, which writes it in the address bar. */
export function setLayout(next: Layout) {
  setLayoutNow(next);
  try {
    const url = new URL(globalThis.location.href);
    url.searchParams.set("layout", next);
    globalThis.history.replaceState(globalThis.history.state, "", url);
    if (import.meta.env.DEV && window.parent !== window) window.parent.postMessage({ type: "golem-dev-query", name: "layout", value: next }, "*");
  } catch {
    // A sandboxed page may not rewrite its URL; the choice then lasts while the page is open.
  }
}

/** A small "Variants" tab in the bottom-right corner, in development only; a click opens the
 * layouts, and a click outside, Esc, or the tab again closes them. */
export function LayoutSwitcher() {
  if (!import.meta.env.DEV) return null;
  const [open, setOpen] = createSignal(false);
  let box: HTMLDivElement | undefined;
  onSettled(() => {
    const onClick = (event: MouseEvent) => {
      if (box && !box.contains(event.target as Node)) setOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape" && open()) {
        event.stopPropagation();
        setOpen(false);
      }
    };
    document.addEventListener("click", onClick);
    document.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("click", onClick);
      document.removeEventListener("keydown", onKey, true);
    };
  });
  return (
    <div class="m-layout-switch" ref={(element: HTMLDivElement) => (box = element)}>
      <Show when={open()}>
        <fieldset class="m-viz-switch-menu">
          <legend>Chat page layout (dev only)</legend>
          <For each={Object.keys(LAYOUTS) as Layout[]}>
            {(choice) => (
              <label>
                <input type="radio" name="m-layout" value={choice} checked={layout() === choice} onChange={() => setLayout(choice)} />
                <span>
                  <strong>
                    {choice} · {LAYOUTS[choice].name}
                  </strong>
                  <span class="m-quiet"> — {LAYOUTS[choice].about}</span>
                </span>
              </label>
            )}
          </For>
        </fieldset>
      </Show>
      <button type="button" class="m-viz-switch-tab" aria-expanded={open() ? "true" : "false"} onClick={() => setOpen(!open())}>
        Variants · {layout()}
      </button>
    </div>
  );
}
