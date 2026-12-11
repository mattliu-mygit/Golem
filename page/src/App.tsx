import { flush, For, Match, onSettled, Switch } from "solid-js";
import { Compare } from "./Compare";
import { blocking, needsYou, statusLine } from "./format";
import { ChatPage } from "./hillclimb/Chat";
import { ExperimentPage } from "./hillclimb/ExperimentPage";
import { HillClimbs } from "./hillclimb/HillClimbs";
import { NewRun } from "./NewRun";
import { Providers } from "./Providers";
import { rememberedOpen } from "./remembered";
import { RunList } from "./RunList";
import { RunPage } from "./run/RunPage";
import { Settings } from "./Settings";
import type { PageStore } from "./store";
import { Tools } from "./Tools";
import { Trends } from "./Trends";

const SIDEBAR_KEY = "golem.sidebar";

/**
 * The page's views, by route, with Golem's own tab sidebar, since Prompting Time folds its
 * sidebar while a plugin page is open: the run list at / (one run at /runs/<id>, and two checked
 * runs side by side at /compare/<id>/<id>), Hill climbs at /hillclimbs (one at
 * /hillclimbs/<experiment id>, and one chat with the orchestrator agent beside its newest hill
 * climb at /hillclimbs/chat/<chat id>), Trends at /trends, New run at /new (and /new?from=<id> for Edit
 * and rerun), /providers, /tools, and /settings.
 * Prompting Time's `open {route}` selects the tab. « at the sidebar's top, or ⌘B (Ctrl+B), folds it
 * to a rail, an arrow and "Golem · 2 need you" turned 90 degrees as Whooper's; a click on the rail or
 * ⌘B again opens it, and the browser keeps the choice for every tab.
 */
export function App(props: { store: PageStore }) {
  const store = props.store;
  const kind = () => store.place().kind;
  const runId = () => {
    const place = store.place();
    return place.kind === "run" ? place.runId : null;
  };
  const experimentId = () => {
    const place = store.place();
    return place.kind === "hillclimb" ? place.experimentId : null;
  };
  const chatId = () => {
    const place = store.place();
    return place.kind === "chat" ? place.chatId : null;
  };
  const signedOut = () => store.state.providers?.providers.filter(blocking).length ?? 0;
  const tabs = () => [
    { kind: "runs", route: "/", label: "Runs", count: store.state.runs && needsYou(store.state.runs) ? `${needsYou(store.state.runs)} need you` : "" },
    { kind: "hillclimbs", route: "/hillclimbs", label: "Hill climbs", count: "" },
    { kind: "trends", route: "/trends", label: "Trends", count: "" },
    { kind: "new", route: "/new", label: "New run", count: "" },
    { kind: "providers", route: "/providers", label: "Providers", count: signedOut() ? `${signedOut()} signed out` : "" },
    { kind: "tools", route: "/tools", label: "Tools", count: "" },
    { kind: "settings", route: "/settings", label: "Settings", count: "" },
  ];
  const comparing = () => {
    const place = store.place();
    return place.kind === "compare" ? place.runIds : null;
  };
  const [sideOpen, setSideOpenNow] = rememberedOpen(SIDEBAR_KEY);
  let side: HTMLElement | undefined;
  let rail: HTMLButtonElement | undefined;
  let fold: HTMLButtonElement | undefined;
  // The control that had the focus leaves the page, so the focus moves to the one that replaces it;
  // ⌘B while typing elsewhere leaves the focus where it is.
  const setSideOpen = (open: boolean) => {
    const moveFocus = (open ? rail : side)?.contains(document.activeElement) ?? false;
    setSideOpenNow(open);
    flush();
    if (moveFocus) (open ? fold : rail)?.focus();
  };
  onSettled(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key.toLowerCase() !== "b" || !(event.metaKey || event.ctrlKey) || event.altKey || event.shiftKey || event.isComposing) return;
      event.preventDefault();
      setSideOpen(!sideOpen());
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  });
  const railWords = () => {
    const runs = store.state.runs ? needsYou(store.state.runs) : 0;
    return ["Golem", runs ? `${runs} need you` : "", signedOut() ? `${signedOut()} signed out` : ""].filter(Boolean).join(" · ");
  };
  const current = (tab: string) =>
    kind() === tab || (tab === "runs" && (kind() === "run" || kind() === "compare")) || (tab === "hillclimbs" && (kind() === "hillclimb" || kind() === "chat"));
  return (
    <div class="m-page" data-folded={sideOpen() ? undefined : ""}>
      <button type="button" class="m-side-rail" ref={(element: HTMLButtonElement) => (rail = element)} hidden={sideOpen()} aria-expanded="false" aria-keyshortcuts="Meta+B Control+B" onClick={() => setSideOpen(true)}>
        <span aria-hidden="true">»</span>
        <span class="m-side-rail-label">{railWords()}</span>
      </button>
      <aside class="m-side" ref={(element: HTMLElement) => (side = element)} hidden={!sideOpen()}>
        <div class="m-brand">
          <div class="m-brand-title">
            <strong>Golem</strong>
            <button
              type="button"
              class="m-side-fold"
              ref={(element: HTMLButtonElement) => (fold = element)}
              aria-label="Fold the sidebar"
              aria-expanded="true"
              aria-keyshortcuts="Meta+B Control+B"
              onClick={() => setSideOpen(false)}
            >
              «
            </button>
          </div>
          <span>{statusLine(store.state.runs)}</span>
        </div>
        <nav aria-label="Golem">
          <For each={tabs()}>
            {(tab) => (
              <button type="button" class="m-tab-button" aria-current={current(tab.kind) ? "page" : undefined} onClick={() => store.open(tab.route)}>
                <span>{tab.label}</span>
                <span class={{ "m-count": true, "m-failed": tab.kind === "providers" && signedOut() > 0 }}>{tab.count}</span>
              </button>
            )}
          </For>
        </nav>
      </aside>
      <main class="m-main">
        <Switch>
          <Match when={runId()} keyed>
            {(id: string) => <RunPage store={store} runId={id} />}
          </Match>
          <Match when={comparing()} keyed>
            {(runIds: [string, string]) => <Compare store={store} runIds={runIds} />}
          </Match>
          <Match when={experimentId()} keyed>
            {(id: string) => <ExperimentPage store={store} experimentId={id} />}
          </Match>
          <Match when={chatId()} keyed>
            {(id: string) => <ChatPage store={store} chatId={id} />}
          </Match>
          <Match when={kind() === "hillclimbs"}>
            <HillClimbs store={store} />
          </Match>
          <Match when={kind() === "trends"}>
            <Trends store={store} />
          </Match>
          <Match when={kind() === "new"}>
            <NewRun store={store} />
          </Match>
          <Match when={kind() === "providers"}>
            <Providers store={store} />
          </Match>
          <Match when={kind() === "tools"}>
            <Tools store={store} />
          </Match>
          <Match when={kind() === "settings"}>
            <Settings store={store} />
          </Match>
          <Match when={true}>
            <RunList store={store} />
          </Match>
        </Switch>
      </main>
    </div>
  );
}
