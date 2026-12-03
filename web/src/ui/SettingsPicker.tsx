import { createSignal, For, onCleanup, Show } from "solid-js";
import type { AgentSettings } from "../gen/AgentSettings";
import type { Effort } from "../gen/Effort";
import { EFFORTS, effortLabel, MODELS, modelLabel, settingsBrief } from "../lib/agentSettings";

/** The composer's model/effort menu: a quiet chevron (plus what's not default) that opens upward. */
export function SettingsPicker(props: { value: AgentSettings; changed: boolean; onChange: (s: AgentSettings) => void }) {
  const [open, setOpen] = createSignal(false);
  let root!: HTMLSpanElement;

  const close = (e: Event) => {
    if (e instanceof KeyboardEvent ? e.key === "Escape" : !root.contains(e.target as Node)) setOpen(false);
  };
  function toggle() {
    const next = !open();
    setOpen(next);
    if (next) {
      document.addEventListener("pointerdown", close);
      document.addEventListener("keydown", close);
    } else {
      document.removeEventListener("pointerdown", close);
      document.removeEventListener("keydown", close);
    }
  }
  onCleanup(() => {
    document.removeEventListener("pointerdown", close);
    document.removeEventListener("keydown", close);
  });

  // A name typed elsewhere (a spawn, an older session) stays pickable.
  const models = () => {
    const m = props.value.model;
    const known: { value: string | null; label: string }[] = [{ value: null, label: "Default" }, ...MODELS];
    return m !== null && !MODELS.some((x) => x.value === m) ? [...known, { value: m, label: m }] : known;
  };
  const efforts: (Effort | null)[] = [null, ...EFFORTS];
  const brief = () => settingsBrief(props.value);

  return (
    <span class="menu pick" ref={root}>
      <button
        type="button"
        class="pick-btn"
        classList={{ changed: props.changed }}
        aria-haspopup="menu"
        aria-expanded={open()}
        title={`Model: ${modelLabel(props.value.model)} · Effort: ${effortLabel(props.value.effort)}${props.changed ? " (from this message on)" : ""}`}
        onClick={toggle}
      >
        <Show when={brief()}>{(b) => <span>{b()}</span>}</Show>
        <span aria-hidden="true">⌄</span>
      </button>
      <Show when={open()}>
        <div class="menu-list up" role="menu">
          <span class="pick-h">Model</span>
          <For each={models()}>
            {(m) => (
              <button
                role="menuitemradio"
                aria-checked={props.value.model === m.value}
                onClick={() => props.onChange({ ...props.value, model: m.value })}
              >
                {m.label}
              </button>
            )}
          </For>
          <span class="pick-h">Effort</span>
          <For each={efforts}>
            {(e) => (
              <button
                role="menuitemradio"
                aria-checked={props.value.effort === e}
                onClick={() => props.onChange({ ...props.value, effort: e })}
              >
                {effortLabel(e)}
              </button>
            )}
          </For>
        </div>
      </Show>
    </span>
  );
}
