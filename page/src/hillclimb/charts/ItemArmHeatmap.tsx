import { createSignal, For, Show, untrack } from "solid-js";
import { plural } from "../../format";
import { meanOf, type VizItemScores } from "../vizTypes";
import { one } from "./common";

/** How dark a cell is for a mean score from 1 to 5, as a percent of the text color: darker is
 * higher. At most 36%, where the score, in the text color, still has 4.5:1 against the cell in the
 * light and dark themes; past it, neither the text color nor the background's reaches 4.5:1. */
const shade = (score: number) => (Number.isFinite(score) ? Math.round(4 + ((Math.min(5, Math.max(1, score)) - 1) / 4) * 32) : 0);

/** The widest gap between two judges of the same arm on the item. */
export const spreadOf = (row: VizItemScores) => Math.max(0, ...Object.values(row.scores).map((scores) => (scores.length > 1 ? Math.max(...scores) - Math.min(...scores) : 0)));

/** One item's answers: each arm's judge scores and their mean, and how far its judges differ. */
function ItemAnswers(props: { row: VizItemScores; arms: readonly string[] }) {
  return (
    <div class="m-chart-detail" role="region" aria-label={`Answers for ${props.row.item}`}>
      <p>
        <span class="m-mono">{props.row.item}</span>
        <span class="m-quiet">
          {" "}
          · {props.row.source} · judges differ by up to {spreadOf(props.row)}
        </span>
      </p>
      <ul class="m-list">
        <For each={props.arms}>
          {(arm) => (
            <li>
              <span class="m-mono">{arm}</span>{" "}
              <Show when={props.row.scores[arm]?.length} fallback={<span class="m-quiet">no score</span>}>
                judges {props.row.scores[arm].join(", ")} · mean {one(meanOf(props.row.scores[arm]))}
              </Show>
            </li>
          )}
        </For>
      </ul>
    </div>
  );
}

/**
 * Items × arms: one row per item and one column per arm, the base first, each cell the item's
 * mean judge score on the primary metric, darker when higher, with the number written in it. A click
 * on a row opens that item's answers under the table, and another click closes them.
 */
export function ItemArmHeatmap(props: { items: readonly VizItemScores[]; arms: readonly string[]; every: boolean }) {
  const [open, setOpen] = createSignal<string | null>(null);
  const rows = () => [...props.items].sort((a, b) => a.item.localeCompare(b.item, undefined, { numeric: true }));
  const opened = () => rows().find((row) => row.item === open()) ?? null;
  return (
    <Show when={rows().length} fallback={<p class="m-quiet">No item has scores yet.</p>}>
      <div class="m-chart-body">
        <div class="m-heat-wrap">
          <table class="m-heat" aria-label="Mean judge score per item and arm">
            <thead>
              <tr>
                <th scope="col">Item</th>
                <For each={props.arms}>{(arm) => <th scope="col" class="m-mono">{arm}</th>}</For>
              </tr>
            </thead>
            <tbody>
              <For each={rows()}>
                {(row) => (
                  <tr data-open={open() === row.item ? "" : undefined} onClick={() => setOpen(open() === row.item ? null : row.item)}>
                    <th scope="row">
                      <button type="button" class="m-link m-mono" aria-expanded={open() === row.item ? "true" : "false"}>
                        {row.item}
                      </button>
                    </th>
                    <For each={props.arms}>
                      {(arm) => {
                        // Read once: a new read of the result makes new rows, and so new cells.
                        const score = untrack(() => meanOf(row.scores[arm] ?? []));
                        return (
                          <td
                            data-score={Number.isFinite(score) ? score : undefined}
                            style={{ "background-color": `color-mix(in srgb, var(--s-text) ${shade(score)}%, transparent)` }}
                          >
                            {one(score)}
                          </td>
                        );
                      }}
                    </For>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
        </div>
        <p class="m-quiet">
          Darker is a higher mean score, from 1 to 5. Click an item for its answers' scores.
          <Show when={!props.every}> Only the {plural(rows().length, "item")} the judges disagreed on most: the result doesn't list every item's scores yet.</Show>
        </p>
        <Show when={opened()}>{(row) => <ItemAnswers row={row()} arms={props.arms} />}</Show>
      </div>
    </Show>
  );
}
