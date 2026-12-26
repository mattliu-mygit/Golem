import { createMemo, createSignal, For, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import { Button, ChevronDownIcon, ChevronRightIcon, createFeedback, FeedbackLine } from "solid-ditto";
import { plural, SEP, shortTime } from "../format";
import { PageHeader } from "../PageHeader";
import type { ExperimentCard } from "../shared/types";
import type { PageStore } from "../store";
import { ClimbHistory } from "./charts/ClimbHistory";
import type { ChatCard } from "./chatTypes";
import { climbColor, climbPoints } from "./vizTypes";
import { CHAT_STATUS_WORDS, harnessName, STATUS_WORDS } from "./words";

/** The open-state key of the group of hill climbs no chat made; chat IDs are never empty. */
const NOT_FROM_A_CHAT = "";

/**
 * The hill climbs grouped by the chat whose agent made them, newest chat first, and New chat, the
 * tab's one action, which starts a chat and opens it. Each group is a header that opens and closes
 * it, with the chat's title, agent, status, how many hill climbs it made, and its newest hill
 * climb's status and verdict; open, it has Open chat, the chat's climb chart, which opens a hill
 * climb on click, and its hill climbs, newest first. Only the newest chat's group starts open; a
 * group the user opens or closes stays so while the page reads again. The hill climbs no chat made
 * close the list in their own group, which starts closed.
 */
export function HillClimbs(props: { store: PageStore }) {
  const store = props.store;
  const list = () => store.state.experiments;
  const chats = () => store.state.chats?.chats ?? [];
  const feedback = createFeedback();
  const startChat = () => {
    if (store.heldNow() || feedback.busy()) return;
    void feedback.run("Starting a chat…", async () => {
      await store.newChat();
      return {};
    });
  };
  /** The chat's hill climbs as the experiments list has them, newest first. */
  const cardsOf = (chat: ChatCard): ExperimentCard[] =>
    chat.experiments.flatMap((id) => {
      const card = list()?.experiments.find((found) => found.experiment_id === id);
      return card ? [card] : [];
    });
  const unlinked = createMemo(() => {
    const linked = new Set(chats().flatMap((chat) => chat.experiments));
    return (list()?.experiments ?? []).filter((card) => !linked.has(card.experiment_id));
  });
  const newestUnlinked = () => unlinked()[0] ?? null;
  // The groups the user opened or closed, by chat ID; the others follow their default. A signal of
  // the component's, so it outlives each read of the chats.
  const [toggled, setToggled] = createSignal<Record<string, boolean>>({});
  const isOpen = (key: string, byDefault: boolean) => toggled()[key] ?? byDefault;
  const toggle = (key: string, byDefault: boolean) => setToggled((was) => ({ ...was, [key]: !(was[key] ?? byDefault) }));
  const newestChat = () => chats()[0]?.chat_id;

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
        <FeedbackLine line={feedback.line()} onDismiss={feedback.clear} />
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
          <div class="m-hc-groups">
            <Show when={chats().length === 0}>
              <p class="m-hint">No chats yet. New chat asks the agent to plan and run a hill climb for you.</p>
            </Show>
            {/* Keyed by chat, so a read again keeps each group as it is. */}
            <For each={chats()} keyed={(chat) => chat.chat_id}>
              {(chat) => {
                const cards = createMemo(() => cardsOf(chat()));
                const newest = () => cards()[0] ?? null;
                const byDefault = () => chat().chat_id === newestChat();
                return (
                  <ClimbGroup
                    store={store}
                    title={chat().title || "Untitled chat"}
                    facts={
                      <>
                        {harnessName(chat().harness)}{SEP}{shortTime(chat().created_at)}{SEP}
                        <span class={{ "m-warning": chat().status === "needs_you" }}>{CHAT_STATUS_WORDS[chat().status]}</span>
                        {SEP}
                        {plural(chat().experiments.length, "experiment")}
                      </>
                    }
                    status={newest() ? STATUS_WORDS[newest()!.status] : "No hill climb yet"}
                    failed={newest()?.status === "failed"}
                    verdict={newest()?.verdict ?? null}
                    open={isOpen(chat().chat_id, byDefault())}
                    onToggle={() => toggle(chat().chat_id, byDefault())}
                    cards={cards()}
                    chatId={chat().chat_id}
                  />
                );
              }}
            </For>
            <Show when={unlinked().length}>
              <ClimbGroup
                store={store}
                title={`Not from a chat · ${unlinked().length}`}
                facts={<>Hill climbs started outside a chat</>}
                status={newestUnlinked() ? STATUS_WORDS[newestUnlinked()!.status] : ""}
                failed={newestUnlinked()?.status === "failed"}
                verdict={newestUnlinked()?.verdict ?? null}
                open={isOpen(NOT_FROM_A_CHAT, false)}
                onToggle={() => toggle(NOT_FROM_A_CHAT, false)}
                cards={unlinked()}
              />
            </Show>
          </div>
        </Show>
      </div>
    </section>
  );
}

/**
 * One group of the list: a header button whose words say what the group holds and whether it is
 * open, and, open, Open chat for a chat's group, the group's climb chart, and its hill climbs,
 * newest first, each in its climb color with its number as the chart shows it, its question, which
 * opens it, its ID, when it was created, and its split, its status in words, red when it failed,
 * and its verdict once it has one.
 */
function ClimbGroup(props: {
  store: PageStore;
  title: string;
  facts: JSX.Element;
  /** The newest hill climb's status in words. */
  status: string;
  failed: boolean;
  verdict: string | null;
  open: boolean;
  onToggle: () => void;
  /** Newest first. */
  cards: readonly ExperimentCard[];
  chatId?: string;
}) {
  const points = createMemo(() => climbPoints(props.cards));
  const openClimb = (id: string) => props.store.open(`/hillclimbs/${encodeURIComponent(id)}`);
  /** A card's place in the group's climb, oldest first, as the chart numbers and colors it. */
  const slot = (card: ExperimentCard) => props.cards.length - 1 - props.cards.indexOf(card);
  return (
    <section class="m-hc-group" aria-label={props.title}>
      <button type="button" class="m-hc-group-head" aria-expanded={props.open ? "true" : "false"} onClick={() => props.onToggle()}>
        <span class="m-caret" aria-hidden="true">
          {props.open ? <ChevronDownIcon /> : <ChevronRightIcon />}
        </span>
        <span class="m-hc-group-title">{props.title}</span>
        <span class={{ "m-status": true, "m-failed": props.failed }}>{props.status}</span>
        <span class="m-facts">{props.facts}</span>
        <Show when={props.verdict}>{(verdict) => <span class="m-hc-verdict-text m-quiet">{verdict()}</span>}</Show>
      </button>
      <Show when={props.open}>
        <div class="m-hc-group-body">
          <Show when={props.chatId}>
            {(chatId) => (
              <div class="m-actions">
                <Button onClick={() => props.store.open(`/hillclimbs/chat/${encodeURIComponent(chatId())}`)}>Open chat</Button>
              </div>
            )}
          </Show>
          <Show when={points().length}>
            <section class="m-chart-panel" aria-label="Climb">
              <ClimbHistory points={points()} onOpen={openClimb} />
            </section>
          </Show>
          <ul class="m-runs" aria-label="Hill climbs">
            <For each={props.cards} keyed={(card) => card.experiment_id} fallback={<li class="m-hint">No hill climb yet.</li>}>
              {(card) => (
                <li class="m-card m-hc-card">
                  <i class={`m-climb-swatch ${climbColor(slot(card()))}`} aria-hidden="true" />
                  <div class="m-card-body">
                    <button type="button" class="m-title" onClick={() => openClimb(card().experiment_id)}>
                      {card().question || "Untitled hill climb"}
                    </button>
                    <span class="m-facts">
                      {slot(card()) + 1}. <span class="m-mono">{card().experiment_id}</span>
                      {SEP}
                      {shortTime(card().created_at)}
                      <Show when={card().split}>
                        {SEP}
                        {card().split} split
                      </Show>
                    </span>
                    <Show when={card().verdict}>{(verdict) => <span class="m-hc-verdict-text m-quiet">{verdict()}</span>}</Show>
                  </div>
                  <span class={{ "m-status": true, "m-failed": card().status === "failed" }}>{STATUS_WORDS[card().status]}</span>
                </li>
              )}
            </For>
          </ul>
        </div>
      </Show>
    </section>
  );
}
