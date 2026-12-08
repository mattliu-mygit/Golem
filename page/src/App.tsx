import { For, Match, Switch } from "solid-js";
import { Compare } from "./Compare";
import { blocking, needsYou, statusLine } from "./format";
import { ChatPage } from "./hillclimb/Chat";
import { ExperimentPage } from "./hillclimb/ExperimentPage";
import { HillClimbs } from "./hillclimb/HillClimbs";
import { NewRun } from "./NewRun";
import { Providers } from "./Providers";
import { RunList } from "./RunList";
import { RunPage } from "./run/RunPage";
import { Settings } from "./Settings";
import type { PageStore } from "./store";
import { Tools } from "./Tools";
import { Trends } from "./Trends";

/**
 * The page's views, by route, with Monopole's own tab sidebar, since Prompting Time folds its
 * sidebar while a plugin page is open: the run list at / (one run at /runs/<id>, and two checked
 * runs side by side at /compare/<id>/<id>), Hill climbs at /hillclimbs (one at
 * /hillclimbs/<experiment id>, and one chat with the orchestrator agent beside its newest hill
 * climb at /hillclimbs/chat/<chat id>), Trends at /trends, New run at /new (and /new?from=<id> for Edit
 * and rerun), /providers, /tools, and /settings.
 * Prompting Time's `open {route}` selects the tab.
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
  const current = (tab: string) =>
    kind() === tab || (tab === "runs" && (kind() === "run" || kind() === "compare")) || (tab === "hillclimbs" && (kind() === "hillclimb" || kind() === "chat"));
  return (
    <div class="m-page">
      <aside class="m-side">
        <div class="m-brand">
          <strong>Monopole</strong>
          <span>{statusLine(store.state.runs)}</span>
        </div>
        <nav aria-label="Monopole">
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
