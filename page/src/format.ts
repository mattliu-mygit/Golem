import type { ProviderCheck, ProviderState } from "./protocol";

const TIME = new Intl.DateTimeFormat("en-US", { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
const CLOCK = new Intl.DateTimeFormat("en-US", { hour: "numeric", minute: "2-digit", second: "2-digit" });

/** "Nov 26, 11:14 AM", in the Mac's time zone. */
export const shortTime = (iso: string) => TIME.format(new Date(iso));

/** "3:04:05 PM", in the Mac's time zone. */
export const clock = (iso: string) => (Number.isFinite(Date.parse(iso)) ? CLOCK.format(new Date(iso)) : "");

/** "1 item", "3 items". */
export const plural = (count: number, one: string, many = `${one}s`) => `${count.toLocaleString()} ${count === 1 ? one : many}`;

export const score = (value: number) => value.toFixed(2);

/** "+0.20" or "−0.30", with a minus sign rather than a hyphen. */
export const signed = (value: number) => `${value < 0 ? "−" : "+"}${score(Math.abs(value))}`;

export const PROVIDER_WORDS: Record<ProviderState, string> = {
  signed_in: "Signed in",
  signed_out: "Signed out",
  outdated: "Needs an update",
  not_installed: "Not installed",
  unknown: "Couldn't tell",
};

/** Whether a provider stops the experiment steps that call it: a CLI that is signed out, or too
 * old for eevee to run. */
export const blocking = (provider: ProviderCheck["providers"][number]) => provider.state === "signed_out" || provider.state === "outdated";

/** "1 signed out", "2 outdated", "1 signed out, 1 outdated", or "" when nothing blocks. */
export function blockedWords(providers: ProviderCheck["providers"]): string {
  const count = (state: string) => providers.filter((provider) => provider.state === state).length;
  return [
    [count("signed_out"), "signed out"],
    [count("outdated"), "outdated"],
  ]
    .filter(([found]) => found)
    .map(([found, words]) => `${found} ${words}`)
    .join(", ");
}

/** The " · " between facts on one line, its first space unbreakable, so a fact that wraps takes its
 * dot to the line it ends rather than starting the next line with one. */
export const SEP = "\u00a0· ";
