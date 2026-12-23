import "solid-ditto/styles.css";
import "./app.css";
import "./app-viz.css";
import { onSettled } from "solid-js";
import { render } from "@solidjs/web";
import { App } from "./App";
import { parentLink } from "solid-ditto/plugin-page";
import { createPageStore } from "./store";

render(() => {
  const store = createPageStore(parentLink());
  onSettled(() => {
    store.ready();
    return store.dispose;
  });
  return <App store={store} />;
}, document.getElementById("root")!);
