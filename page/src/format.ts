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
  not_installed: "Not installed",
  unknown: "Couldn't tell",
};

/** Whether a provider stops the experiment steps that call it: a CLI that is signed out. */
export const blocking = (provider: ProviderCheck["providers"][number]) => provider.state === "signed_out";
