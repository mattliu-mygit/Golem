import { createMemo, createSignal, For, Show } from "solid-js";
import { plural } from "../../format";
import type { VizItemScores } from "../vizTypes";
import { pressKeys, scale } from "solid-ditto/viz";
import { boxWidth } from "./common";

/** The widest the square lays out; narrower, it lays out at its box's width (`boxWidth`). */
const SIZE = 300;
const PAD = 40;
const SCORES = [1, 2, 3, 4, 5];

/** One answer the first two judges both scored. */
interface Answer {
  item: string;
  arm: string;
  first: number;
  second: number;
}

/** Where judge 1 and judge 2 met on the 1–5 grid, with the answers there. */
interface Cell {
  first: number;
  second: number;
  answers: Answer[];
}

/**
 * Judge 1 vs judge 2: each answer the first two judges scored, placed at judge 1's score across and
 * judge 2's up. Answers that land on the same scores share a circle, sized by and labeled with how
 * many; on the diagonal the judges agreed. A click on a circle lists its answers; another closes
 * them.
 */
export function JudgeAgreement(props: { items: readonly VizItemScores[]; arms: readonly string[]; every: boolean }) {
  const [open, setOpen] = createSignal<string | null>(null);
  const answers = createMemo(() =>
    props.items.flatMap((row) =>
      props.arms.flatMap((arm) => {
        const scores = row.scores[arm] ?? [];
        return scores.length >= 2 ? [{ item: row.item, arm, first: Math.round(scores[0]), second: Math.round(scores[1]) }] : [];
      }),
    ),
  );
  const cells = createMemo(() => {
    const byKey = new Map<string, Cell>();
    for (const answer of answers()) {
      const key = `${answer.first}-${answer.second}`;
      const cell = byKey.get(key) ?? { first: answer.first, second: answer.second, answers: [] };
      cell.answers.push(answer);
      byKey.set(key, cell);
    }
    return [...byKey.values()];
  });
  const most = () => Math.max(1, ...cells().map((cell) => cell.answers.length));
  const same = () => answers().filter((answer) => answer.first === answer.second).length;
  const near = () => answers().filter((answer) => Math.abs(answer.first - answer.second) <= 1).length;
  const { width: size, ref } = boxWidth(SIZE);
  const at = (score: number) => scale(1, 5, PAD, size() - 16)(score);
  const up = (score: number) => scale(1, 5, size() - PAD, 16)(score);
  const key = (cell: Cell) => `${cell.first}-${cell.second}`;
  const opened = () => cells().find((cell) => key(cell) === open()) ?? null;
  const toggle = (cell: Cell) => setOpen(open() === key(cell) ? null : key(cell));

  return (
    <Show when={answers().length} fallback={<p class="m-quiet">No answer has two judges' scores yet.</p>}>
      <div class="m-chart-body" ref={ref}>
        <p>
          The judges gave the same score on {same()} of {plural(answers().length, "answer")}, and were within one point on {near()}.
        </p>
        <svg class="m-viz m-viz-square" viewBox={`0 0 ${size()} ${size()}`} role="group" aria-label="Judge 1's score against judge 2's per answer">
          <line class="m-viz-base" x1={at(1)} y1={up(1)} x2={at(5)} y2={up(5)} />
          <For each={SCORES}>
            {(score) => (
              <>
                <text class="m-viz-tick" x={at(score)} y={size() - PAD + 18} text-anchor="middle">
                  {score}
                </text>
                <text class="m-viz-tick" x={PAD - 14} y={up(score) + 4} text-anchor="middle">
                  {score}
                </text>
              </>
            )}
          </For>
          <text class="m-viz-tick" x={(PAD + size()) / 2} y={size() - 4} text-anchor="middle">
            judge 1
          </text>
          <text class="m-viz-tick" x={10} y={size() / 2} text-anchor="middle" transform={`rotate(-90 10 ${size() / 2})`}>
            judge 2
          </text>
          <For each={cells()}>
            {(cell) => (
              <g
                class={{ "m-viz-cell": true, "m-viz-picked": open() === key(cell) }}
                role="button"
                tabindex={0}
                aria-label={`Judge 1 ${cell.first}, judge 2 ${cell.second}: ${plural(cell.answers.length, "answer")}`}
                aria-expanded={open() === key(cell) ? "true" : "false"}
                onClick={() => toggle(cell)}
                onKeyDown={pressKeys(() => toggle(cell))}
              >
                <circle cx={at(cell.first)} cy={up(cell.second)} r={6 + 12 * Math.sqrt(cell.answers.length / most())} />
                <text x={at(cell.first)} y={up(cell.second) + 4} text-anchor="middle">
                  {cell.answers.length}
                </text>
              </g>
            )}
          </For>
        </svg>
        <Show
          when={opened()}
          fallback={
            <p class="m-quiet">
              On the dashed diagonal the judges agreed. Click a circle for its answers.
              <Show when={!props.every}> Only the items the judges disagreed on most: the result doesn't list every item's scores yet.</Show>
            </p>
          }
        >
          {(cell) => (
            <div class="m-chart-detail" role="region" aria-label={`Answers judge 1 scored ${cell().first} and judge 2 ${cell().second}`}>
              <p>
                Judge 1 {cell().first}, judge 2 {cell().second} · {plural(cell().answers.length, "answer")}
              </p>
              <p class="m-quiet m-mono">{cell().answers.map((answer) => `${answer.item} ${answer.arm}`).join(" · ")}</p>
            </div>
          )}
        </Show>
      </div>
    </Show>
  );
}
