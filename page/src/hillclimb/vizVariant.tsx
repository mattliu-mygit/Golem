import { createSignal, For, onSettled, Show } from "solid-js";

// Prototype only: which chart layout the hill-climb pages show, kept in the page's URL as ?viz=A,
// B, or C, and a dev-only switcher that opens on click. Delete with the layouts not chosen.

export type Viz = "A" | "B" | "C";

export const VIZ_LAYOUTS: Record<Viz, { name: string; about: string }> = {
  A: { name: "Inline", about: "charts under the verdict, the less used ones folded" },
  B: { name: "Charts view", about: "Summary and Charts in a switch; Charts is a grid of panels" },
  C: { name: "One at a time", about: "one chart under the verdict, picked from a row of names" },
};

function readViz(): Viz {
  try {
    const asked = new URLSearchParams(globalThis.location?.search ?? "").get("viz");
    return asked === "B" || asked === "C" ? asked : "A";
  } catch {
    return "A";
  }
}

const [viz, setVizNow] = createSignal<Viz>(readViz());
export { viz };

/** Shows layout `next` and writes it in the URL, so a reload keeps it. */
export function setViz(next: Viz) {
  setVizNow(next);
  try {
    const url = new URL(globalThis.location.href);
    url.searchParams.set("viz", next);
    globalThis.history.replaceState(globalThis.history.state, "", url);
  } catch {
    // A sandboxed page may not rewrite its URL; the choice then lasts while the page is open.
  }
}

/** A small "Layout" tab in the corner, in development only; a click opens the three layouts, and
 * a click outside, Esc, or the tab again closes them. */
export function VizSwitcher() {
  if (!import.meta.env.DEV) return null;
  const [open, setOpen] = createSignal(false);
  let box: HTMLDivElement | undefined;
  onSettled(() => {
    const onClick = (event: MouseEvent) => {
      if (box && !box.contains(event.target as Node)) setOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpen(false);
    };
    document.addEventListener("click", onClick);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("click", onClick);
      document.removeEventListener("keydown", onKey);
    };
  });
  return (
    <div class="m-viz-switch" ref={(element: HTMLDivElement) => (box = element)}>
      <Show when={open()}>
        <fieldset class="m-viz-switch-menu">
          <legend>Chart layout (dev only)</legend>
          <For each={Object.keys(VIZ_LAYOUTS) as Viz[]}>
            {(layout) => (
              <label>
                <input type="radio" name="m-viz" value={layout} checked={viz() === layout} onChange={() => setViz(layout)} />
                <span>
                  <strong>
                    {layout} · {VIZ_LAYOUTS[layout].name}
                  </strong>
                  <span class="m-quiet"> — {VIZ_LAYOUTS[layout].about}</span>
                </span>
              </label>
            )}
          </For>
        </fieldset>
      </Show>
      <button type="button" class="m-viz-switch-tab" aria-expanded={open() ? "true" : "false"} onClick={() => setOpen(!open())}>
        Layout {viz()}
      </button>
    </div>
  );
}
