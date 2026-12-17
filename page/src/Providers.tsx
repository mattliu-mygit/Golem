import { createSignal, For, Show } from "solid-js";
import { Button, StatusDot, TextField, type Status } from "solid-ditto";
import { blocking, PROVIDER_WORDS, shortTime } from "./format";
import type { ProviderCheck, SignIn } from "./protocol";
import { PageHeader } from "./PageHeader";
import type { PageStore } from "./store";

type Provider = ProviderCheck["providers"][number];

const CLIS = new Set(["claude", "codex", "devin"]);
/** The providers the check covers; a check saved before Golem dropped W&B and OpenAI keys still
 * lists those, which the page leaves out until the next check. */
const CHECKED = new Set(["claude", "codex", "devin", "cursor"]);
const COMMANDS: Record<string, string> = { claude: "claude auth login", codex: "codex login", devin: "devin auth login" };
const DEVICE_COMMAND = "codex login --device-auth";
export const CODEX_WARNING = "Starting sign-in removes the current Codex login, even if you cancel.";

/** Red for a provider that stops experiment steps, green for one that works, no color otherwise. */
function dotFor(provider: Provider): Status {
  if (provider.state === "signed_in") return "success";
  return blocking(provider) ? "error" : "idle";
}

const SIGN_IN_WORDS: Record<SignIn["state"], string> = {
  waiting: "Waiting for the browser…",
  signed_in: "Signed in.",
  failed: "The sign-in failed.",
  timed_out: "The sign-in timed out.",
  cancelled: "You cancelled the sign-in.",
  stopped: "The sign-in stopped without finishing.",
};

/**
 * Whether each CLI an experiment step can call is signed in, from the last check, with Check all.
 * A CLI that isn't signed in gets Sign in, which runs its own login after Prompting Time's
 * confirmation and waits for the browser; Codex warns first, since starting its login removes the
 * current one. A CLI too old for eevee shows eevee's message instead, since signing in can't help.
 */
export function Providers(props: { store: PageStore }) {
  const store = props.store;
  // The provider whose Codex warning is open.
  const [asking, setAsking] = createSignal<string | null>(null);
  const [signingIn, setSigningIn] = createSignal<string | null>(null);
  const [deviceAuth, setDeviceAuth] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);

  async function signIn(provider: string, device = false) {
    setAsking(null);
    setError(null);
    setSigningIn(provider);
    setDeviceAuth(device);
    try {
      await store.signIn(provider, device);
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : String(failure));
    } finally {
      setSigningIn(null);
    }
  }

  const signInState = () => store.state.providers?.sign_in ?? null;
  const shown = () => store.state.providers?.providers.filter((provider) => CHECKED.has(provider.id)) ?? [];
  const waiting = () => {
    const found = signInState();
    return found?.state === "waiting" ? found.provider : signingIn();
  };

  return (
    <section class="m-tab m-providers">
      <PageHeader
        title="Providers"
        meta={store.state.providers?.checked_at ? `Checked ${shortTime(store.state.providers.checked_at)}` : "Not checked yet"}
        menu={[{ value: "refresh", label: "Read again" }]}
        onMenu={() => store.refresh()}
      >
        <Button variant="primary" onClick={() => void store.checkProviders()} disabled={store.state.checking || store.held()}>
          {store.state.checking ? "Checking…" : "Check providers"}
        </Button>
      </PageHeader>
      <div class="m-column">
      <Show when={store.state.loadError ?? error()}>
        {(text) => (
          <p class="m-error" role="alert">
            {text()}
          </p>
        )}
      </Show>
      <Show when={shown().length}>
        <ul class="m-list m-provider-list">
          <For each={shown()}>
            {(provider) => (
              <li>
                <span class="m-status">
                  <StatusDot status={dotFor(provider)} />
                  <strong>{provider.title}</strong>
                </span>
                <span>{PROVIDER_WORDS[provider.state]}</span>
                <span class="m-actions">
                  <Show when={provider.detail}>{(detail) => <span class="m-quiet">{detail()}</span>}</Show>
                  <Show when={CLIS.has(provider.id) && provider.state !== "not_installed" && provider.state !== "outdated" && (provider.state !== "signed_in" || provider.id === "codex")}>
                    <Button
                      disabled={waiting() !== null || store.held()}
                      onClick={() => (provider.id === "codex" ? setAsking("codex") : void signIn(provider.id))}
                    >
                      {provider.state === "signed_in" ? "Sign in again" : "Sign in"}
                    </Button>
                  </Show>
                </span>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <Show when={asking() === "codex"}>
        <div class="m-panel" role="dialog" aria-label="Sign in to Codex">
          <h3>Sign in to Codex</h3>
          <p class="m-warning">{CODEX_WARNING}</p>
          <p class="m-quiet">Golem runs {COMMANDS.codex}; it finishes when the browser returns to localhost:1455.</p>
          <p class="m-quiet">
            Or sign in with a device code, when the browser can't reach this Mac: Golem runs {DEVICE_COMMAND}, which shows a link and a
            one-time code to enter there.
          </p>
          <div class="m-actions">
            <Button variant="primary" onClick={() => void signIn("codex")} disabled={store.held()}>
              Start sign-in
            </Button>
            <Button onClick={() => void signIn("codex", true)} disabled={store.held()}>
              Use a device code
            </Button>
            <Button onClick={() => setAsking(null)}>Cancel</Button>
          </div>
        </div>
      </Show>
      <Show when={waiting()}>
        {(provider) => (
          <SignInPanel
            store={store}
            provider={provider()}
            command={provider() === "codex" && (deviceAuth() || signInState()?.device_code) ? DEVICE_COMMAND : COMMANDS[provider()]}
            state={signInState()}
          />
        )}
      </Show>
      <Show when={!waiting() && signInState()}>
        {(last) => (
          <p class="m-hint">
            Last sign-in, {COMMANDS[last().provider] ?? last().provider}: {SIGN_IN_WORDS[last().state]}
            {last().message && last().state !== "signed_in" ? ` ${last().message}` : ""}
          </p>
        )}
      </Show>
      <p class="m-hint">Checks run each CLI's status command; they call no model.</p>
      </div>
    </section>
  );
}

function SignInPanel(props: { store: PageStore; provider: string; command: string; state: SignIn | null }) {
  const [code, setCode] = createSignal("");
  const [error, setError] = createSignal<string | null>(null);
  const current = () => (props.state?.provider === props.provider ? props.state : null);

  async function attempt(work: () => Promise<unknown>) {
    setError(null);
    try {
      await work();
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : String(failure));
    }
  }

  return (
    <div class="m-panel" role="dialog" aria-label={`Signing in with ${props.command}`}>
      <h3>Signing in with {props.command}</h3>
      <p class="m-status">
        <StatusDot status="running" />
        Waiting for the browser… Finish signing in there; this closes on its own.
      </p>
      <Show
        when={current()?.device_code}
        fallback={
          <Show when={current()?.link}>
            {(link) => (
              <p class="m-quiet">
                Browser didn't open? Copy this link into it: <span class="m-mono">{link()}</span>
              </p>
            )}
          </Show>
        }
      >
        {(code) => (
          <dl class="m-kv">
            <dt>Open</dt>
            <dd class="m-mono">{current()?.link ?? "the link Codex printed"}</dd>
            <dt>Enter the code</dt>
            <dd class="m-mono m-device-code">{code()}</dd>
          </dl>
        )}
      </Show>
      <div class="m-actions">
        {/* A device-code sign-in takes its code in the browser, not here. */}
        <Show when={!current()?.device_code}>
          <TextField label="Code from the browser, if it shows one" value={code()} onInput={(event) => setCode(event.currentTarget.value)} />
          <Button
            disabled={!code().trim()}
            onClick={() =>
              void attempt(async () => {
                await props.store.sendSignInCode(props.provider, code().trim());
                setCode("");
              })
            }
          >
            Submit code
          </Button>
        </Show>
        <Button onClick={() => void attempt(() => props.store.cancelSignIn(props.provider))}>Cancel sign-in</Button>
      </div>
      <Show when={error()}>
        {(text) => (
          <p class="m-error" role="alert">
            {text()}
          </p>
        )}
      </Show>
    </div>
  );
}
