import { flush, For, Match, onSettled, Switch } from "solid-js";
import { createNarrowFold } from "solid-ditto";
import { blockedWords } from "./format";
import { ChatPage } from "./hillclimb/Chat";
import { ExperimentPage } from "./hillclimb/ExperimentPage";
import { HillClimbs } from "./hillclimb/HillClimbs";
import { Providers } from "./Providers";
import { rememberedOpen } from "./remembered";
import { Settings } from "./Settings";
import type { PageStore } from "./store";

const SIDEBAR_KEY = "golem.sidebar";
/** Narrower than this, the page folds the sidebar to its rail, so the open tab keeps the width. */
const SIDEBAR_FITS_REM = 48;

/**
 * The page's views, by route, with Golem's own tab sidebar, since Prompting Time folds its
 * sidebar while a plugin page is open: Hill climbs at / and /hillclimbs (one at
 * /hillclimbs/<experiment id>, and one chat with the orchestrator agent beside its newest hill
 * climb at /hillclimbs/chat/<chat id>), /providers, and /settings.
 * Prompting Time's `open {route}` selects the tab. « at the sidebar's top, or ⌘B (Ctrl+B), folds it
 * to a rail, an arrow and "Golem · 1 signed out" turned 90 degrees as Whooper's; a click on the rail or
 * ⌘B again opens it, and the page keeps the choice for every tab. In a page narrower than 48rem, as
 * Prompting Time's plugin pane often is, the sidebar starts folded whatever the choice, and a tab
 * picked from it folds it again.
 */
export function App(props: { store: PageStore }) {
  const store = props.store;
  const kind = () => store.place().kind;
  const experimentId = () => {
    const place = store.place();
    return place.kind === "hillclimb" ? place.experimentId : null;
  };
  const chatId = () => {
    const place = store.place();
    return place.kind === "chat" ? place.chatId : null;
  };
  const blocked = () => blockedWords(store.state.providers?.providers ?? []);
  const tabs = () => [
    { kind: "hillclimbs", route: "/", label: "Hill climbs", count: "" },
    { kind: "providers", route: "/providers", label: "Providers", count: blocked() },
    { kind: "settings", route: "/settings", label: "Settings", count: "" },
  ];
  const [sideChosen, setSideChosen] = rememberedOpen(SIDEBAR_KEY);
  const fit = createNarrowFold(SIDEBAR_FITS_REM);
  const sideOpen = () => (fit.narrow() ? fit.opened() : sideChosen());
  let side: HTMLElement | undefined;
  let rail: HTMLButtonElement | undefined;
  let fold: HTMLButtonElement | undefined;
  // The control that had the focus leaves the page, so the focus moves to the one that replaces it;
  // ⌘B while typing elsewhere leaves the focus where it is.
  const setSideOpen = (open: boolean) => {
    const moveFocus = (open ? rail : side)?.contains(document.activeElement) ?? false;
    if (!fit.narrow()) setSideChosen(open);
    else if (open) fit.open();
    else fit.close();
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
  const openTab = (route: string) => {
    store.open(route);
    if (fit.narrow()) setSideOpen(false);
  };
  const railWords = () => ["Golem", blocked()].filter(Boolean).join(" · ");
  const current = (tab: string) => kind() === tab || (tab === "hillclimbs" && (kind() === "hillclimb" || kind() === "chat"));
  return (
    <div class="m-page" ref={fit.observe} data-folded={sideOpen() ? undefined : ""}>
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
        </div>
        <nav aria-label="Golem">
          <For each={tabs()}>
            {(tab) => (
              <button type="button" class="m-tab-button" aria-current={current(tab.kind) ? "page" : undefined} onClick={() => openTab(tab.route)}>
                <span>{tab.label}</span>
                <span class={{ "m-count": true, "m-failed": tab.kind === "providers" && blocked() !== "" }}>{tab.count}</span>
              </button>
            )}
          </For>
        </nav>
      </aside>
      <main class="m-main">
        <Switch>
          <Match when={experimentId()} keyed>
            {(id: string) => <ExperimentPage store={store} experimentId={id} />}
          </Match>
          <Match when={chatId()} keyed>
            {(id: string) => <ChatPage store={store} chatId={id} />}
          </Match>
          <Match when={kind() === "providers"}>
            <Providers store={store} />
          </Match>
          <Match when={kind() === "settings"}>
            <Settings store={store} />
          </Match>
          <Match when={true}>
            <HillClimbs store={store} />
          </Match>
        </Switch>
      </main>
    </div>
  );
}
