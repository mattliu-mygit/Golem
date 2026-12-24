// A copy of solid-ditto 0.18.0's createReader (solid-ditto/plugin-page), which isn't published
// yet: once the page takes 0.18.0, import createReader from there and delete this file.
import type { HostConnection } from "solid-ditto/plugin-page";

export interface Reader {
  /**
   * Runs the read action `action` with `args`, as connection.call does, but at most once at a
   * time for the same action and arguments: asked while that read runs, as when `changed` notices
   * come faster than the read answers, it runs once more after the running one ends, and every ask
   * in the meantime gets that next run's answer. So ten notices during one read cost two reads,
   * not ten, and the last answer reflects every change.
   */
  read(action: string, args?: readonly string[]): Promise<unknown>;
}

/**
 * Reads through `connection` without piling up identical reads, for a page that reads again on
 * each `changed` notice: see Reader.read. Use it for read actions only; an action that changes
 * something, or asks for a confirmation, goes through connection.call each time.
 */
export function createReader(connection: Pick<HostConnection, "call">): Reader {
  /** Each read running, by action and arguments, with the run that waits for it, if any. */
  const reads = new Map<string, { running: Promise<unknown>; next: Promise<unknown> | null }>();
  return {
    read(action, args = []) {
      const key = JSON.stringify([action, ...args]);
      const entry = reads.get(key);
      if (entry) {
        entry.next ??= entry.running.then(run, run);
        return entry.next;
      }
      const running = run();
      reads.set(key, { running, next: null });
      return running;

      /** Calls the action; once it ends, the read that waited, if any, becomes the running one. */
      function run(): Promise<unknown> {
        const call = Promise.resolve().then(() => connection.call(action, args));
        const settle = () => {
          const now = reads.get(key);
          if (now?.next) {
            // The waiting run starts now; asks from here on wait for it.
            reads.set(key, { running: now.next, next: null });
          } else if (now) reads.delete(key);
        };
        call.then(settle, settle);
        return call;
      }
    },
  };
}
