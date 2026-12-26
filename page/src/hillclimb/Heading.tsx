import { createContext, useContext } from "solid-js";
import type { JSX } from "@solidjs/web";

/**
 * The level of a hill climb's section headings (Result, Plan, Cost, Progress): h2 on the hill
 * climb's own page, under its h1 title, and h3 in the chat's panel, under the panel's h2 title, so
 * the levels never skip one. ExperimentPage sets it.
 */
export const SectionLevel = createContext<2 | 3>(3);

/** A section's heading at the hill climb's section level, or with `sub` one level under it. */
export function SectionHeading(props: { sub?: boolean; class?: string; children: JSX.Element }) {
  const level = useContext(SectionLevel) + (props.sub ? 1 : 0);
  if (level === 2) return <h2 class={props.class}>{props.children}</h2>;
  if (level === 3) return <h3 class={props.class}>{props.children}</h3>;
  return <h4 class={props.class}>{props.children}</h4>;
}
