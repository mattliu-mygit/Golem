import { createMemo, For, Show } from "solid-js";
import { Button } from "@prompting-time/ui";
import { createFeedback, FeedbackLine } from "../feedback";
import { shortTime } from "../format";
import { PageHeader } from "../PageHeader";
import { plural } from "../run/words";
import type { ExperimentCard } from "../shared/types";
import type { PageStore } from "../store";
import { ClimbHistory } from "./charts/ClimbHistory";
import type { ChatCard } from "./chatTypes";
import { Fold } from "./Fold";
import { viz, VizSwitcher } from "./vizVariant";
import { climbPoints } from "./vizTypes";
import { CHAT_STATUS_WORDS, harnessName, STATUS_WORDS } from "./words";

/**
 * The chats with the orchestrator agent, each with its newest hill climb's status and verdict, and
 * New chat, the tab's one action, which starts a chat and opens it. Then the climb so far, each
 * finished hill climb's best arm against its base, which opens it on click. Under them, every hill climb,
 * newest first, as `experiments` lists them: its question, which opens it, its ID, when it was
 * created, and its split, its status in words, red when it failed, and its verdict once it has one.
 */
export function HillClimbs(props: { store: PageStore }) {
  const store = props.store;
  const list = () => store.state.experiments;
  const feedback = createFeedback();
  const startChat = () => {
    if (store.heldNow() || feedback.busy()) return;
    void feedback.run("Starting a chat…", async () => {
      await store.newChat();
      return {};
    });
  };
  /** The chat's newest hill climb, as the experiments list has it. */
  const newest = (chat: ChatCard): ExperimentCard | null => {
    const id = chat.experiments[0];
    return id === undefined ? null : (list()?.experiments.find((card) => card.experiment_id === id) ?? null);
  };
  const climb = createMemo(() => climbPoints(list()?.experiments ?? []));
  const openClimb = (id: string) => store.open(`/hillclimbs/${encodeURIComponent(id)}`);
  return (
    <section class="m-tab">
      <PageHeader
        title="Hill climbs"
        meta={list() ? plural(list()!.experiments.length, "hill climb") : undefined}
        menu={[{ value: "refresh", label: "Read again" }]}
        onMenu={() => store.refresh()}
      >
        <Button variant="primary" disabled={store.held() || feedback.pending()} onClick={startChat}>
          New chat
        </Button>
      </PageHeader>
      <div class="m-column">
        <FeedbackLine feedback={feedback} />
        <Show
          when={list()}
          fallback={
            <Show when={store.state.loadError} fallback={<p class="m-hint" role="status">Reading hill climbs…</p>}>
              {(error) => (
                <p class="m-error" role="alert">
                  {error()}
                </p>
              )}
            </Show>
          }
        >
          {(shown) => (
            <>
              <h2 class="m-hc-list-title">Chats</h2>
              <ul class="m-runs" aria-label="Chats">
                <For
                  each={store.state.chats?.chats ?? []}
                  fallback={<li class="m-hint">No chats yet. New chat asks the agent to plan and run a hill climb for you.</li>}
                >
                  {(chat) => (
                    <li class="m-card m-hc-card">
                      <div class="m-card-body">
                        <button type="button" class="m-title" onClick={() => store.open(`/hillclimbs/chat/${encodeURIComponent(chat.chat_id)}`)}>
                          {chat.title || "Untitled chat"}
                        </button>
                        <span class="m-facts">
                          {harnessName(chat.harness)} · {shortTime(chat.created_at)} ·{" "}
                          <span class={{ "m-warning": chat.status === "needs_you" }}>{CHAT_STATUS_WORDS[chat.status]}</span>
                        </span>
                        <Show when={newest(chat)?.verdict}>{(verdict) => <span class="m-hc-verdict-text m-quiet">{verdict()}</span>}</Show>
                      </div>
                      <span class={{ "m-status": true, "m-failed": newest(chat)?.status === "failed" }}>
                        {newest(chat) ? STATUS_WORDS[newest(chat)!.status] : "No hill climb yet"}
                      </span>
                    </li>
                  )}
                </For>
              </ul>
              <Show when={climb().length}>
                <section class="m-panel" aria-label="Climb so far">
                  <Show
                    when={viz() === "C"}
                    fallback={
                      <>
                        <h3>Climb so far</h3>
                        <ClimbHistory points={climb()} onOpen={openClimb} />
                      </>
                    }
                  >
                    <Fold label={`Climb so far · ${plural(climb().length, "result")}`}>
                      <ClimbHistory points={climb()} onOpen={openClimb} />
                    </Fold>
                  </Show>
                </section>
              </Show>
              <h2 class="m-hc-list-title">Hill climbs</h2>
              <ul class="m-runs" aria-label="Hill climbs">
                <For each={shown().experiments} fallback={<li class="m-hint">No hill climbs yet.</li>}>
                  {(card) => (
                    <li class="m-card m-hc-card">
                      <div class="m-card-body">
                        <button type="button" class="m-title" onClick={() => store.open(`/hillclimbs/${encodeURIComponent(card.experiment_id)}`)}>
                          {card.question || "Untitled hill climb"}
                        </button>
                        <span class="m-facts">
                          <span class="m-mono">{card.experiment_id}</span> · {shortTime(card.created_at)}
                          <Show when={card.split}> · {card.split} split</Show>
                        </span>
                        <Show when={card.verdict}>{(verdict) => <span class="m-hc-verdict-text m-quiet">{verdict()}</span>}</Show>
                      </div>
                      <span class={{ "m-status": true, "m-failed": card.status === "failed" }}>{STATUS_WORDS[card.status]}</span>
                    </li>
                  )}
                </For>
              </ul>
            </>
          )}
        </Show>
      </div>
      <VizSwitcher />
    </section>
  );
}
