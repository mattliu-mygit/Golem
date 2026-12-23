# Charts in your reply: ditto-view blocks

To show a chart, write a fenced code block tagged `ditto-view` holding one JSON object. The app
draws it, with a table form and keyboard access. Compute every number yourself; the chart only
draws what you give it. Text is shown as plain text: no HTML, Markdown, URLs, or colors.

````
```ditto-view
{ "ditto_view": 2, "kind": "ranking", "title": "...", "summary": "...", "metric": { ... }, "data": { ... } }
```
````

Every view has:

- `"ditto_view": 2` and a `kind` (below). (Views with 1 still draw.)
- `title` (up to 200 characters) and `summary`: the finding in one sentence, shown above the chart.
- Views are often drawn compact, in a side panel: the first 5 rows and "and N more", without `note`, with "Maximize" for the rest. Make the title a short sentence that states the finding ("opus-high orders the rungs best", not "Judges by metric"), and keep `summary` to one short line the title doesn't already say, such as the count behind it ("over 2 items"). How to read the chart ("each dot is one item") goes in `note`, which the larger view shows. The rows that matter most go first, by the sort or by your order.
- From fewer than about 20 values, give counts, not decimals: `"count": "4 of 6"` on a row (shown in place of the value), and "over 2 items" in the summary.
- `metric` (optional): `{ "label", "unit", "better": "higher" | "lower" | "target", "target", "min", "max", "decimals", "scale": "log", "interval": { "level": 0.95, "method": "resampling the 5 items" } }`. `better: "target"` needs `target` (the best value, such as 0 for a bias).
- `metrics` (optional, on ranking, intervals, ladder, experiment) instead of `metric`: a list of metrics, each with an `id` and the fields of `metric` (and an optional `summary` for when it is picked), plus `metric_default`. The reader picks the metric and the order (best first or worst first). Each row then gives `by_metric`: `{ "<metric id>": number | null | { "value", "lo", "hi", "n", "count": "41/45", "rank_range": [1, 4], "tone", "words" } }`, not `value`. Compute rank ranges and tones yourself, per metric. A ladder may have both: `metric` is its rung axis, `metrics` sort its members.
- `highlight` (optional): ids drawn highlighted at first.
- `note` (optional): method and caveats, shown under the chart.
- `data`: the kind's data, below. Unknown fields are errors. Numbers must be finite. Ids must be unique. No id, rung, heatmap row or column, bump column, group, facet, or key in `by_metric`, `values`, `items`, or `extra` may be a name every JavaScript object already has, such as `constructor`, `toString`, `valueOf`, or `__proto__`.

Rows, lines, and cells may have `"tone": "good" | "bad" | "warn" | "neutral"` and `"words"` (the
word shown beside the mark, such as "beats base"). You never pick colors. In ranking and intervals, a
row with a good, bad, or warn tone and a word draws its dot in the tone's color, such as the leader in
green with "first".

## Kinds

**ranking**: a leaderboard, sorted best first by `metric.better`. Optional `lo`/`hi` range, `n`, `group`, `extra` (up to 3 secondary values). `"show_extra": "row"` draws the extra values as columns beside each row's value, such as time per item beside quality.

```json
{ "ditto_view": 2, "kind": "ranking", "title": "Judges by rung pairs ordered right", "summary": "swe-2-medium orders the most pairs right.", "metric": { "label": "pairs in order", "better": "higher", "min": 0, "max": 1 }, "data": { "rows": [ { "id": "swe2", "label": "swe-2-medium", "value": 0.91, "n": 45 }, { "id": "opus48", "label": "claude-opus-4-8-medium", "value": 0.8, "n": 45, "tone": "warn", "words": "7 ties" } ] } }
```

With several metrics:

```json
{ "ditto_view": 2, "kind": "ranking", "title": "Judges by a metric you pick", "summary": "swe-2-medium orders the most pairs right; opus-4-8-medium separates the rungs most.", "metrics": [ { "id": "pairs", "label": "Rung pairs ordered right", "better": "higher", "min": 0, "max": 1, "interval": { "level": 0.95, "method": "resampling the 5 items" } }, { "id": "gap", "label": "How clearly it separates rungs", "unit": "points", "better": "higher" } ], "metric_default": "pairs", "data": { "rows": [ { "id": "j_swe2", "label": "swe-2-medium", "by_metric": { "pairs": { "value": 0.91, "lo": 0.84, "hi": 0.96, "count": "41/45", "rank_range": [1, 2] }, "gap": { "value": 0.4, "tone": "warn", "words": "squeezes the middle rungs" } } }, { "id": "j_opus48", "label": "claude-opus-4-8-medium", "by_metric": { "pairs": 0.8, "gap": 2.2 } } ] } }
```

Rows of ranking, intervals, scatter points, and dist rows may have a `facet` (and `data.facet_label`): they draw as small multiples, one panel per facet on a shared axis. Ids must be unique within a facet; the same id in two facets is the same member, highlighted in both.

**intervals**: each row's value with its 95% range, in your order, against a reference line.

```json
{ "ditto_view": 2, "kind": "intervals", "title": "Each rung vs plausible", "summary": "Every rung above plausible clears it.", "metric": { "label": "closeness difference", "unit": "points" }, "data": { "reference": { "value": 0, "label": "same as plausible" }, "rows": [ { "id": "verbatim", "label": "verbatim", "value": 2.8, "lo": 2.33, "hi": 3.27, "tone": "good", "words": "beats plausible" } ] } }
```

**ladder**: a known order (best first; a nested array is a tie) and each member's value per rung, one line per member. Rungs out of order are flagged. Optional per member: `value`, `items` (per-item values per rung).

```json
{ "ditto_view": 2, "kind": "ladder", "title": "Mean closeness per rung", "summary": "opus-4-8 spreads the middle rungs; swe-2 squeezes them.", "metric": { "label": "closeness", "min": 1, "max": 5 }, "data": { "order": [["verbatim", "paraphrase"], "partial", "plausible", "offtopic"], "members": [ { "id": "opus48", "label": "claude-opus-4-8-medium", "values": { "verbatim": 5, "paraphrase": 5, "partial": 3.8, "plausible": 1.6, "offtopic": 1.4 } } ] } }
```

**heatmap**: rows × columns, one array of cells per row; `null` is not measured. A cell may be `{ "value", "tone", "words" }`.

```json
{ "ditto_view": 2, "kind": "heatmap", "title": "Closeness per judge and rung", "summary": "All judges agree at the ends.", "data": { "row_label": "Judge", "column_label": "Rung", "rows": ["opus-4-8", "swe-2"], "columns": ["partial", "plausible"], "cells": [[3.8, 1.6], [2.6, null]] } }
```

`"mode": "matrix"` draws a symmetric matrix, such as agreement between judges: rows and columns the same list, cells symmetric, the lower triangle only, colors from `metric.min` to `metric.max` (both required). A cell object may add `n` and `extra` (up to 3 values, such as exact agreement). When the values sit in a narrow band (such as 0.84 to 1.0), add `"scale": "data"` to color around their median instead (then `min` and `max` aren't needed). Past about 8 columns, add `"numbers": "select"`: small cells under turned column names that write numbers only for the row the reader picks. `cell_label` says what one cell holds, written above the table as "Each cell: …".

A cell may give `"count"` (such as `"33"` or `"33/40"`), written in place of its value; the value still colors it. In a matrix, `"numbered": true` puts each row's number before its name and heads the columns with the numbers, so long names fit a side panel.

```json
{ "ditto_view": 2, "kind": "heatmap", "title": "Agreement between judges", "summary": "The Claude judges agree most.", "metric": { "label": "weighted kappa", "min": 0, "max": 1 }, "data": { "mode": "matrix", "rows": ["opus-4-8", "sonnet-5-5", "swe-2"], "columns": ["opus-4-8", "sonnet-5-5", "swe-2"], "cells": [[null, 0.71, 0.58], [0.71, null, { "value": 0.63, "n": 25, "extra": { "exact agreement": 0.72 } }], [0.58, { "value": 0.63, "n": 25, "extra": { "exact agreement": 0.72 } }, null]] } }
```

**series**: lines of points `[x, y]` or `[x, y, lo, hi]`; `x.kind` is `index`, `number`, or `time` (ISO strings, labeled in the reader's time zone; `"time_zone": "utc"` labels them in UTC). `"derive": "best_so_far"` adds a dashed best-so-far line.

```json
{ "ditto_view": 2, "kind": "series", "title": "Top judge per hill climb", "summary": "The best gap rose to 2.2 on the second climb.", "metric": { "label": "gap", "better": "higher" }, "data": { "x": { "label": "hill climb", "kind": "index" }, "derive": "best_so_far", "lines": [ { "id": "top", "label": "top judge's gap", "points": [[1, 1.1], [2, 2.2], [3, 1.6]] } ] } }
```

**scatter**: points `{ "id", "x", "y", "label", "group", "count" }`; `"diagonal": true` draws the line where x = y (agreement). Identical points merge and add their counts.

```json
{ "ditto_view": 2, "kind": "scatter", "title": "Judge 1 vs judge 2", "summary": "They agree on most answers.", "data": { "x": { "label": "judge 1", "min": 1, "max": 5 }, "y": { "label": "judge 2", "min": 1, "max": 5 }, "diagonal": true, "points": [ { "id": "a1", "x": 4, "y": 4 }, { "id": "a2", "x": 2, "y": 3 } ] } }
```

Axes may have `"unit"`, `"scale": "log"` (values above 0), and `"better": "higher" | "lower"`. `"frontier": true` (needs `better` on both axes) draws the Pareto frontier, the points no other point beats on both. `"labels"`: `auto`, `all`, `frontier`, `none`. `"connect": "group"` joins each group's points in the order you give them, such as one model's thinking levels low to high; `"selected"` joins only the picked point's group, for more than about 4 groups. Points may have `x_lo`, `x_hi`, `y_lo`, `y_hi`; `"intervals": "selected"` draws them only for the picked point (`"all"` by default), for more than about 8 points.

```json
{ "ditto_view": 2, "kind": "scatter", "title": "Cost against quality", "summary": "swe-2 medium is on the frontier; more thinking doesn't help opus.", "data": { "x": { "label": "cost per item", "unit": "USD", "scale": "log", "better": "lower" }, "y": { "label": "rung pairs in order", "better": "higher" }, "frontier": true, "labels": "frontier", "connect": "group", "points": [ { "id": "opus-low", "label": "opus low", "group": "opus", "x": 0.021, "y": 0.76, "y_lo": 0.7, "y_hi": 0.82 }, { "id": "opus-high", "label": "opus high", "group": "opus", "x": 0.052, "y": 0.82 }, { "id": "swe2-med", "label": "swe-2 medium", "group": "swe-2", "x": 0.004, "y": 0.91 } ] } }
```

**dist**: each row's raw values (`values`, null for not measured), one row per member. `mode`: `auto` (default: counts for discrete scores, points under 20 values a row, raincloud up to 200, box above), `points`, `counts`, `box`, `raincloud`. `levels` lists discrete scores, such as 1 to 5. In `points`, a row's `groups` (one name per value, such as each score's rung, with `data.group_label`) color the dots by group with a key; `"stack": "across"` keeps each row one dot tall, for one row per judge.

```json
{ "ditto_view": 2, "kind": "dist", "title": "Scores per rung", "summary": "swe-2 gives partial and plausible drafts the same scores.", "metric": { "label": "closeness", "min": 1, "max": 5 }, "data": { "mode": "points", "facet_label": "judge", "rows": [ { "id": "partial", "label": "partial", "facet": "swe-2-medium", "values": [3, 3, 2, 3, 2] }, { "id": "plausible", "label": "plausible", "facet": "swe-2-medium", "values": [2, 2, 3, 2, 2] } ] } }
```

**bump**: each row's rank across ordered `columns` (metrics, hill climbs; at least one), one value per column; two columns make a slope chart. `better`: one direction per column (default higher). `"show": "value"` plots the values instead of ranks.

```json
{ "ditto_view": 2, "kind": "bump", "title": "Ranks under the two metrics", "summary": "The two metrics reverse the order.", "data": { "columns": ["pairs in order", "partial − plausible gap"], "better": ["higher", "higher"], "rows": [ { "id": "j_swe2", "label": "swe-2-medium", "values": [0.91, 0.4] }, { "id": "j_opus48", "label": "claude-opus-4-8-medium", "values": [0.8, 2.2] } ] } }
```

**table**: columns `{ "label", "unit", "decimals" }` and rows of cells (string, number, null, or `{ "value", "tone", "words" }`).

```json
{ "ditto_view": 2, "kind": "table", "title": "Cost per judge", "summary": "swe-2 is the cheapest.", "data": { "columns": [{ "label": "Judge" }, { "label": "Cost", "unit": "USD", "decimals": 2 }], "rows": [["swe-2-medium", 0.42], ["claude-opus-4-8-medium", 1.9]] } }
```

**outcomes**: one bar per row, split into counted outcomes left to right, such as a judge's rung pairs in the right order, tied, and in the wrong order. `outcomes` lists 2 to 6 `{ "id", "label", "tone" }` in bar order; give a tone only to the outcome that needs the reader's eye (such as `"bad"` for wrong order); the rest draw gray. Each row's `counts` are whole numbers by outcome id. `unit` names what is counted. The counts are written in words under each bar.

```json
{ "ditto_view": 2, "kind": "outcomes", "title": "Each judge's pairs, by outcome", "summary": "opus-high puts 9 pairs in the wrong order; the others 3 to 5.", "data": { "unit": "pairs", "outcomes": [ { "id": "right", "label": "right order" }, { "id": "tied", "label": "tied" }, { "id": "wrong", "label": "wrong order", "tone": "bad" } ], "rows": [ { "id": "opus", "label": "opus-high", "counts": { "right": 297, "tied": 54, "wrong": 9 }, "words": "the most wrong order" }, { "id": "swe2", "label": "swe-2-medium", "counts": { "right": 285, "tied": 72, "wrong": 3 } } ] } }
```

**items**: items worth reading, such as the drafts the judges split on. `columns` `{ "id", "label", "short" }` (`short`, such as `"1"`, heads a narrow column; a key pairs it with the label); `rows` `{ "id", "label", "detail", "values": { "<column id>": number | null }, "emphasis": ["<column id>"] }`, with `emphasis_label` saying what a bold value means; `flagged` `{ "id", "label", "reason", "tone" }` lists items to act on first, grouped by reason; `more` counts rows you left out.

```json
{ "ditto_view": 2, "kind": "items", "title": "Drafts the judges split on", "summary": "1 broken item, and 2 drafts the judges split on.", "data": { "row_label": "Split draft", "columns": [ { "id": "opus", "label": "opus-high", "short": "1" }, { "id": "swe2", "label": "swe-2-medium", "short": "2" } ], "emphasis_label": "far from the other judges' scores", "flagged": [ { "id": "pr61200", "label": "pr61200-r1", "reason": "Fix: every judge scored the copied comment 1 or 2" } ], "rows": [ { "id": "pr61235:partial", "label": "pr61235-r1", "detail": "partial", "values": { "opus": 5, "swe2": 3 }, "emphasis": ["opus"] }, { "id": "pr61291:offtopic", "label": "pr61291-r1", "detail": "off-topic", "values": { "opus": 1, "swe2": null } } ] } }
```

**section**: a question that folds to its one-line answer: `title` is the question, `summary` the answer, which should stand alone. `data` holds an `id` (the app remembers each section's open state by it), `open` (`"open"` by default, `"closed"`, or `"first_visit"`: open the first time, folded later), `terms` (one line each, `{ "term", "words" }`, the terms the answer needs, each with an example from the data), `views` (charts, without `ditto_view`; no sections or experiments), and `how_to_read` (lines in a closed "How to read this"). A chart inside a section draws its title quietly and leaves its summary to screen readers, so put what the reader must see in the section's answer and terms.

```json
{ "ditto_view": 2, "kind": "section", "title": "Which judge puts your drafts in the right order?", "summary": "No clear winner: all 4 at 78–83% of pairs in the right order.", "data": { "id": "order", "terms": [ { "term": "pair", "words": "two drafts of one item, one better than the other; 9 per item." } ], "views": [ { "kind": "ranking", "title": "Pairs in the right order", "summary": "opus-high is first, within noise.", "metric": { "label": "pairs in the right order", "better": "higher" }, "data": { "rows": [ { "id": "opus", "label": "opus-high", "value": 0.83, "lo": 0.78, "hi": 0.87, "count": "297 of 360", "rank_range": [1, 2], "tone": "good", "words": "first, within noise" }, { "id": "swe2", "label": "swe-2-medium", "value": 0.79, "lo": 0.75, "hi": 0.83, "count": "285 of 360", "rank_range": [1, 2] } ] } } ], "how_to_read": [ { "term": "line", "words": "the 95% range from resampling the 40 items." } ] } }
```

**experiment**: `data` holds `question`, `compared` (what is compared, by which metric), an optional `verdict` (the answer in a sentence; leave it out when the leaderboard's title says it), an optional `leaderboard` (a ranking view), and `views` (other views, without `ditto_view`). With `metrics` on the experiment, its children may list metric ids (`"metrics": ["pairs", "gap"]`); one picker drives them all, and a highlight in one child highlights the same id in the others. To answer several questions, make `views` a list of sections, one per question, and the experiment's `title` the verdict: sections draw in place even when the experiment is compact.

## Limits

A view's JSON can be at most 1 MB; larger views are refused, not cut. Summarize instead. Nothing
else is limited: long tables get "Show all", and charts scroll.
