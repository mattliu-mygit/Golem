# Charts in your reply: ditto-view blocks

To show a chart, write a fenced code block tagged `ditto-view` holding one JSON object. The app
draws it, with a table form and keyboard access. Compute every number yourself; the chart only
draws what you give it. Text is shown as plain text: no HTML, Markdown, URLs, or colors.

````
```ditto-view
{ "ditto_view": 1, "kind": "ranking", "title": "...", "summary": "...", "metric": { ... }, "data": { ... } }
```
````

Every view has:

- `"ditto_view": 1` and a `kind` (below).
- `title` (up to 200 characters) and `summary`: the finding in one sentence, shown above the chart.
- `metric` (optional): `{ "label", "unit", "better": "higher" | "lower", "min", "max", "decimals" }`.
- `note` (optional): method and caveats, shown under the chart.
- `data`: the kind's data, below. Unknown fields are errors. Numbers must be finite. Ids must be unique.

Rows, lines, and cells may have `"tone": "good" | "bad" | "warn" | "neutral"` and `"words"` (the
word shown beside the mark, such as "beats base"). You never pick colors.

## Kinds

**ranking**: a leaderboard, sorted best first by `metric.better`. Optional `lo`/`hi` range, `n`, `group`, `extra` (up to 3 secondary values).

```json
{ "ditto_view": 1, "kind": "ranking", "title": "Judges by rung pairs ordered right", "summary": "swe-2-medium orders the most pairs right.", "metric": { "label": "pairs in order", "better": "higher", "min": 0, "max": 1 }, "data": { "rows": [ { "id": "swe2", "label": "swe-2-medium", "value": 0.91, "n": 45 }, { "id": "opus48", "label": "claude-opus-4-8-medium", "value": 0.8, "n": 45, "tone": "warn", "words": "7 ties" } ] } }
```

**intervals**: each row's value with its 95% range, in your order, against a reference line.

```json
{ "ditto_view": 1, "kind": "intervals", "title": "Each rung vs plausible", "summary": "Every rung above plausible clears it.", "metric": { "label": "closeness difference", "unit": "points" }, "data": { "reference": { "value": 0, "label": "same as plausible" }, "rows": [ { "id": "verbatim", "label": "verbatim", "value": 2.8, "lo": 2.33, "hi": 3.27, "tone": "good", "words": "beats plausible" } ] } }
```

**ladder**: a known order (best first; a nested array is a tie) and each member's value per rung, one line per member. Rungs out of order are flagged. Optional per member: `value`, `items` (per-item values per rung).

```json
{ "ditto_view": 1, "kind": "ladder", "title": "Mean closeness per rung", "summary": "opus-4-8 spreads the middle rungs; swe-2 squeezes them.", "metric": { "label": "closeness", "min": 1, "max": 5 }, "data": { "order": [["verbatim", "paraphrase"], "partial", "plausible", "offtopic"], "members": [ { "id": "opus48", "label": "claude-opus-4-8-medium", "values": { "verbatim": 5, "paraphrase": 5, "partial": 3.8, "plausible": 1.6, "offtopic": 1.4 } } ] } }
```

**heatmap**: rows × columns, one array of cells per row; `null` is not measured. A cell may be `{ "value", "tone", "words" }`.

```json
{ "ditto_view": 1, "kind": "heatmap", "title": "Closeness per judge and rung", "summary": "All judges agree at the ends.", "data": { "row_label": "Judge", "column_label": "Rung", "rows": ["opus-4-8", "swe-2"], "columns": ["partial", "plausible"], "cells": [[3.8, 1.6], [2.6, null]] } }
```

**series**: lines of points `[x, y]` or `[x, y, lo, hi]`; `x.kind` is `index`, `number`, or `time` (ISO strings). `"derive": "best_so_far"` adds a dashed best-so-far line.

```json
{ "ditto_view": 1, "kind": "series", "title": "Top judge per hill climb", "summary": "The best gap rose to 2.2 on the second climb.", "metric": { "label": "gap", "better": "higher" }, "data": { "x": { "label": "hill climb", "kind": "index" }, "derive": "best_so_far", "lines": [ { "id": "top", "label": "top judge's gap", "points": [[1, 1.1], [2, 2.2], [3, 1.6]] } ] } }
```

**scatter**: points `{ "id", "x", "y", "label", "group", "count" }`; `"diagonal": true` draws the line where x = y (agreement). Identical points merge and add their counts.

```json
{ "ditto_view": 1, "kind": "scatter", "title": "Judge 1 vs judge 2", "summary": "They agree on most answers.", "data": { "x": { "label": "judge 1", "min": 1, "max": 5 }, "y": { "label": "judge 2", "min": 1, "max": 5 }, "diagonal": true, "points": [ { "id": "a1", "x": 4, "y": 4 }, { "id": "a2", "x": 2, "y": 3 } ] } }
```

**table**: columns `{ "label", "unit", "decimals" }` and rows of cells (string, number, null, or `{ "value", "tone", "words" }`).

```json
{ "ditto_view": 1, "kind": "table", "title": "Cost per judge", "summary": "swe-2 is the cheapest.", "data": { "columns": [{ "label": "Judge" }, { "label": "Cost", "unit": "USD", "decimals": 2 }], "rows": [["swe-2-medium", 0.42], ["claude-opus-4-8-medium", 1.9]] } }
```

**experiment**: `data` holds `question`, `compared` (what is compared, by which metric), `verdict` (the answer in a sentence), an optional `leaderboard` (a ranking view), and `views` (other views, without `ditto_view`).

## Limits

A view's JSON can be at most 1 MB; larger views are refused, not cut. Summarize instead. Nothing
else is limited: long tables get "Show all", and charts scroll.
