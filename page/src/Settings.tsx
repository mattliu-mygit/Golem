import { createMemo, createSignal, createUniqueId, flush, For, Show, untrack } from "solid-js";
import { Button, changedSettings, fieldKey, formValue, Highlight, leafFields, NumberField, searchSettingFields, Select, settingFields, SettingsSearch, SettingsSearchNotes, Textarea, TextField, valueAt, type FormValue, type LeafField } from "solid-ditto";
import schema from "../../schemas/plugin-settings.json";
import { PageHeader } from "./PageHeader";
import type { PageStore } from "./store";

// The fields of schemas/plugin-settings.json, drawn with the settings-form logic Prompting Time's
// own Settings form uses, so both read and send the same values: text, a whole number, a list
// (one item per line), or a group.
const fields = settingFields(JSON.stringify(schema));
const leaves = leafFields(fields);

/** The settings Golem reads each time an action runs, the chat agent's among them, which each New
 * chat reads. Golem's daemon reads every other setting when it starts, so changing one needs a
 * restart. */
const APPLY_NOW = new Set(["chat_harness", "chat_harness_model", "chat_harness_command"]);

/** What Golem uses for a choice nothing is saved for (a missing chat_harness means devin, and a
 * missing chat_level full, as `chat::harness` reads them), shown as the blank choice so a save
 * leaves the setting unsaved. */
const DEFAULT_CHOICE: Record<string, string> = { chat_harness: "Devin (default)", chat_level: "Full (default)" };

/** The field a refusal names: Golem's settings errors start with the setting's key, such as
 * "otel_export must be off or on". */
function fieldOf(reason: string): { key: string; text: string } | null {
  const text = reason.replace(/^Configuration error:\s*/, "");
  const name = /^([a-z_]+(?:\.[a-z_]+)?)\b/.exec(text)?.[1];
  const leaf = leaves.find((leaf) => leaf.path.join(".") === name);
  return leaf ? { key: fieldKey(leaf), text } : null;
}

/**
 * Golem's settings, the same ones Prompting Time's Settings tab edits: read with get-settings,
 * drawn from schemas/plugin-settings.json, and saved with save-settings, which checks them. Only
 * the changed fields are sent. A refusal shows under the field it names, and after a save that
 * changed what the daemon reads when it starts, the page says to restart Golem. A search box above
 * the form shows only the settings that match, with the search's words marked in each title and
 * description; it hides fields without dropping their edits, so Save still sends them, and says how
 * many changed settings it hides. A refusal for a field the
 * search hides shows beside that line, with a Show button that clears the search and focuses the field.
 */
export function Settings(props: { store: PageStore }) {
  const store = props.store;
  const [draft, setDraft] = createSignal<Record<string, FormValue>>({});
  const [saving, setSaving] = createSignal(false);
  const [refusal, setRefusal] = createSignal<{ key: string | null; text: string } | null>(null);
  const [saved, setSaved] = createSignal<{ restart: boolean } | null>(null);
  const value = (leaf: LeafField) => draft()[fieldKey(leaf)] ?? formValue(leaf, valueAt(store.state.settings, leaf.path));
  const changes = createMemo(() => changedSettings(fields, store.state.settings, draft()));
  const dirty = () => Object.keys(changes()).length > 0;
  const [query, setQuery] = createSignal("");
  const found = createMemo(() => searchSettingFields(fields, query()));
  const shown = createMemo(() => new Set(leafFields(found().fields).map(fieldKey)));
  const hiddenEdits = createMemo(() => leaves.filter((leaf) => !shown().has(fieldKey(leaf)) && Object.keys(changedSettings([leaf], store.state.settings, draft())).length > 0).length);
  // The field a refusal names, while the search hides it and so the reason drawn under it.
  const hiddenRefusal = createMemo(() => leaves.find((leaf) => fieldKey(leaf) === refusal()?.key && !shown().has(fieldKey(leaf))) ?? null);
  let form: HTMLFormElement | undefined;
  function reveal(leaf: LeafField) {
    setQuery("");
    flush();
    const key = fieldKey(leaf);
    const control = [...(form?.querySelectorAll<HTMLElement>("[data-setting]") ?? [])].find((control) => control.dataset.setting === key);
    control?.focus();
  }

  function edit(leaf: LeafField, text: string) {
    setDraft((all) => ({ ...all, [fieldKey(leaf)]: text }));
    setSaved(null);
    if (refusal()?.key === fieldKey(leaf) || refusal()?.key === null) setRefusal(null);
  }

  async function save(event: SubmitEvent) {
    event.preventDefault();
    const sent = changes();
    if (!dirty() || saving()) return;
    setSaving(true);
    setRefusal(null);
    setSaved(null);
    try {
      await store.saveSettings(sent);
      setDraft({});
      setSaved({ restart: Object.keys(sent).some((key) => !APPLY_NOW.has(key)) });
    } catch (failure) {
      const reason = failure instanceof Error ? failure.message : String(failure);
      setRefusal(fieldOf(reason) ?? { key: null, text: reason });
    } finally {
      setSaving(false);
    }
  }

  // Each prop is read in JSX, so the field follows the draft, the refusal, and saving.
  const mark = (text: string) => <Highlight text={text} words={found().words} />;
  const hint = (leaf: LeafField) => (leaf.description ? mark(leaf.description) : undefined);
  const error = (leaf: LeafField) => (refusal()?.key === fieldKey(leaf) ? refusal()!.text : undefined);
  // A list, such as chat_harness_command, is one item per line, drawn like TextField's label, hint, and error.
  const list = (leaf: LeafField) => {
    const id = createUniqueId();
    return (
      <div class="pt-field">
        <label class="pt-field-label" for={id}>
          {mark(leaf.title)}
        </label>
        <div class="pt-field-control">
          <Textarea id={id} data-setting={fieldKey(leaf)} label={leaf.title} rows={2} grow value={value(leaf) as string} disabled={saving()} aria-invalid={error(leaf) ? "true" : undefined} aria-describedby={`${id}-hint ${id}-error`} onInput={(event) => edit(leaf, event.currentTarget.value)} />
        </div>
        <Show when={leaf.description}>
          {(text) => (
            <p id={`${id}-hint`} class="pt-field-hint">
              {mark(text())}
            </p>
          )}
        </Show>
        <Show when={error(leaf)}>
          <p id={`${id}-error`} class="pt-field-error">
            {error(leaf)}
          </p>
        </Show>
      </div>
    );
  };
  // A choice's options, led by its default while nothing is saved, whose blank value saves nothing.
  const choices = (leaf: Extract<LeafField, { kind: "choice" | "choices" }>) => {
    const options = leaf.options.map((option) => ({ value: option, label: option }));
    const unset = DEFAULT_CHOICE[leaf.path.join(".")];
    return unset && formValue(leaf, valueAt(store.state.settings, leaf.path)) === "" ? [{ value: "", label: unset }, ...options] : options;
  };
  const field = (leaf: LeafField) =>
    leaf.kind === "list" ? (
      list(leaf)
    ) : leaf.kind === "choice" ? (
      <Select data-setting={fieldKey(leaf)} label={mark(leaf.title)} hint={hint(leaf)} error={error(leaf)} value={value(leaf) as string} disabled={saving()} options={choices(leaf)} onChange={(event) => edit(leaf, event.currentTarget.value)} />
    ) : leaf.kind === "integer" ? (
      <NumberField data-setting={fieldKey(leaf)} label={mark(leaf.title)} hint={hint(leaf)} error={error(leaf)} value={value(leaf) as string} disabled={saving()} step={1} onInput={(event) => edit(leaf, event.currentTarget.value)} />
    ) : (
      <TextField data-setting={fieldKey(leaf)} label={mark(leaf.title)} hint={hint(leaf)} error={error(leaf)} value={value(leaf) as string} disabled={saving()} onInput={(event) => edit(leaf, event.currentTarget.value)} />
    );

  return (
    <section class="m-tab m-settings">
      <PageHeader title="Settings" meta="The settings Prompting Time's Settings tab shows for Golem" menu={[{ value: "refresh", label: "Read again" }]} onMenu={() => store.refresh()} />
      <div class="m-column">
        <Show when={store.state.loadError}>
          {(text) => (
            <p class="m-error" role="alert">
              {text()}
            </p>
          )}
        </Show>
        <Show when={store.state.settings} fallback={<Show when={!store.state.loadError}><p class="m-hint" role="status">Reading the settings…</p></Show>}>
          {/* Outside the form, so Enter in the box doesn't submit it. */}
          <SettingsSearch value={query()} onInput={setQuery} count={found().count} total={found().total} />
          <SettingsSearchNotes query={query()} count={found().count} hiddenEdits={hiddenEdits()} onClear={() => setQuery("")} />
          <Show when={hiddenRefusal()}>
            {(leaf) => (
              <p class="pt-settings-search-note" role="alert">
                <span class="pt-field-error">
                  {leaf().title}: {refusal()?.text}
                </span>
                <Button onClick={() => reveal(leaf())}>Show</Button>
              </p>
            )}
          </Show>
          {/* novalidate: Golem checks the values, so its refusal shows under the field. */}
          <form ref={form} class="m-settings-form" aria-label="Golem settings" novalidate onSubmit={(event) => void save(event)}>
            <p class="m-quiet">{schema.description}</p>
            {/* Keyed by path: the search returns a new object for a group it prunes, and the group's
                fields keep their elements, and so their focus, as the query changes. */}
            <For each={found().fields} keyed={(item) => JSON.stringify(item.path)}>
              {(item) => {
                // A path's kind never changes; only a group's fields do, which item() keeps following.
                const first = untrack(item);
                const groupFields = () => {
                  const group = item();
                  return group.kind === "group" ? leafFields(group.fields) : [];
                };
                return first.kind === "group" ? (
                  <fieldset class="m-panel">
                    <legend>{mark(first.title)}</legend>
                    <Show when={first.description}>{(text) => <p class="m-quiet">{mark(text())}</p>}</Show>
                    <For each={groupFields()}>{field}</For>
                  </fieldset>
                ) : (
                  field(first)
                );
              }}
            </For>
            <Show when={refusal()?.key === null}>
              <p class="m-error" role="alert">
                {refusal()!.text}
              </p>
            </Show>
            <Show when={saved()}>
              {(done) => (
                <p class="m-hint" role="status">
                  {done().restart ? "Saved. Golem's daemon reads these settings when it starts, so restart Golem in Prompting Time to use them." : "Saved."}
                </p>
              )}
            </Show>
            <div class="m-actions">
              <Button disabled={!dirty() || saving()} onClick={() => (setDraft({}), setRefusal(null))}>
                Revert
              </Button>
              <Button type="submit" variant="primary" disabled={!dirty() || saving()}>
                {saving() ? "Saving…" : "Save"}
              </Button>
            </div>
          </form>
        </Show>
      </div>
    </section>
  );
}
