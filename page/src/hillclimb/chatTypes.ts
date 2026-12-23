import type { AgentChoice, ChatState, ChatStatus as FormatStatus } from "solid-ditto/chat";
import type { ChatCardResponse, ChatResponse } from "../shared/api.gen";

// What the chat actions print, as the page reads it: `chats`, `chat-new`, and `chat-read`
// (crates/golem/src/chat/actions.rs). `chat-read`, which every other chat action prints too,
// carries the chat in eevee-chat's format, which solid-ditto's AgentChat draws. `fitsGenerated`
// at the bottom fails the typecheck when these stop matching the generated types.

/** Where a chat is: `waiting` for the daemon to run the user's message, `running` the agent's
 * turn, `needs_you` while the agent waits for an answer to an approval or a question, `stopping`
 * after Stop until the agent stops, or `idle` once the turn ended. */
export type ChatStatus = FormatStatus;

/** What `chat-read --item <chat>` prints. `choice` is the chat's AI, model, effort, and context
 * budget, which its picker changes, or null for a chat that keeps none (cursor, a custom command,
 * or one from before); `level` is how its agent runs, which its chip switches, or null where Golem
 * doesn't change it. `experiments` are the experiments the chat's agent made, newest first; `chat`
 * is the chat itself. */
export interface ChatDetail {
  chat_id: string;
  created_at: string;
  harness: string;
  choice: AgentChoice | null;
  level: "full" | "ask" | null;
  experiments: string[];
  chat: ChatState;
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
