import { createSignal, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import { ChevronDownIcon, ChevronRightIcon } from "solid-ditto";

/** A fold whose one line says what is inside and how many, such as "Log · 7 messages"; a click
 * opens it and another closes it. It stays as the user left it while the page reads again. */
export function Fold(props: { label: string; children: JSX.Element }) {
  const [open, setOpen] = createSignal(false);
  return (
    <div class="m-hc-fold">
      <button type="button" class="m-hc-fold-head" aria-expanded={open() ? "true" : "false"} onClick={() => setOpen(!open())}>
        <span class="m-caret" aria-hidden="true">{open() ? <ChevronDownIcon /> : <ChevronRightIcon />}</span> {props.label}
      </button>
      <Show when={open()}>
        <div class="m-hc-fold-body">{props.children}</div>
      </Show>
    </div>
  );
}
