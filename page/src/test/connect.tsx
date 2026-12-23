import { onSettled } from "solid-js";
import type { HostLink } from "solid-ditto/plugin-page";
import { App } from "../App";
import { createFakeGolem, type FakeHostOptions } from "../fakeHost";
import { createPageStore } from "../store";
import { render } from "./render";

/**
 * Renders the page wired to the fake host. Messages go both ways in a microtask, as postMessage
 * delivers them, and the fake host copies them as postMessage does, so a message that would not
 * survive postMessage fails here.
 */
export function renderWithFakeHost(options: FakeHostOptions = {}) {
  const golem = createFakeGolem(options);
  const link: HostLink = {
    post: (message) => queueMicrotask(() => golem.link.post(message)),
    listen: (receive) => golem.link.listen((data) => queueMicrotask(() => receive(data))),
  };
  render(() => {
    const store = createPageStore(link);
    onSettled(() => {
      store.ready();
      return store.dispose;
    });
    return <App store={store} />;
  });
  return golem;
}
