import type { AgentChoice, ChatState, ChatWindow, ChatStatus as FormatStatus } from "solid-ditto/chat";
import type { ChatCardResponse, ChatResponse } from "../shared/api.gen";

// What the chat actions print, as the page reads it: `chats`, `chat-new`, and `chat-read`
// (crates/golem/src/chat/actions.rs). `chat-read`, which every other chat action prints too,
// carries the chat in eevee-chat's format, which solid-ditto's AgentChat draws. `fitsGenerated`
// at the bottom fails the typecheck when these stop matching the generated types.

/** Where a chat is: `waiting` for the daemon to run the user's message, `running` the agent's
 * turn, `needs_you` while the agent waits for an answer to an approval or a question, `stopping`
 * after Stop until the agent stops, or `idle` once the turn ended. */
export type ChatStatus = FormatStatus;

/** The fields a window of a chat's items adds (`chat-read --limit`, `--before`, `--after`), from
 * eevee-chat's `ChatWindow`, which Ditto exports: `items[i]` is the item at seq `first_seq + i`, its
 * place in the chat from 0, which it keeps as it changes; `total` is how many items the chat has. */
type WindowFields = Omit<ChatWindow, keyof ChatState>;

/** What `chat-read --item <chat>` prints. `title` is its first message on one line, empty
 * before one is sent. `choice` is the chat's AI, model, effort, and context
 * budget, which its picker changes, or null for a chat that keeps none (cursor or a custom
 * command); `default_model` is what it runs while its choice names no model, Golem's
 * `chat_harness_model`, or null where that is the AI's own default; `level` is how its agent runs, which its chip switches, or null where Golem doesn't
 * change it. `experiments` are the experiments the chat's agent made, newest first; `chat`
 * is the chat itself, with the window fields when only a window of its items was read. */
export interface ChatDetail {
  chat_id: string;
  title: string;
  created_at: string;
  harness: string;
  choice: AgentChoice | null;
  default_model: string | null;
  level: "full" | "ask" | null;
  experiments: string[];
  chat: ChatState & Partial<WindowFields>;
}

/** One chat as `chats` lists it: `title` is its first message, empty before one is sent. */
export interface ChatCard {
  chat_id: string;
  created_at: string;
  harness: string;
  status: ChatStatus;
  title: string;
  experiments: string[];
}

/** What `chats` prints, newest first. */
export interface ChatList {
  format: 1;
  chats: ChatCard[];
}

/** What `chat-new` prints: the new chat. */
export type NewChat = ChatDetail;

// These shapes must stay assignable to the generated types the actions are checked against.
export const fitsGenerated = (detail: ChatDetail, card: ChatCard): [ChatResponse, ChatCardResponse] => [detail, card];
