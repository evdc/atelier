// The terminal emulator: xterm.js, in its own chunk, loaded the first time a terminal is shown.
//
// Emulators outlive the drawer: each stays attached in a small cache, so switching tabs or sessions is instant and
// doesn't replay. Output is drawn by xterm (which batches per frame); we acknowledge what it has drawn so the
// server never runs more than a window ahead (see crates/atelier-server/src/sync.rs).

import { FitAddon } from "@xterm/addon-fit";
import { Terminal, type ITheme } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import type { Conn } from "../../lib/conn";

/** Emulators kept alive beyond the one on screen; the least recently shown goes first. */
const KEEP = 8;
/** Acknowledge at once past this many undrawn-but-unacked bytes; otherwise shortly after output stops. */
const ACK_EVERY = 128 * 1024;
const ACK_AFTER_MS = 40;

interface Live {
  term: Terminal;
  fit: FitAddon;
  /** What xterm opened into; moved between containers rather than re-created. */
  el: HTMLDivElement;
  detach: () => void;
  shown: number;
}

const lives = new Map<number, Live>();
let themeWatch = false;

/** Show terminal `id` in `container`. Returns how to take it off screen (it stays alive). */
export async function mount(
  conn: Conn,
  id: number,
  container: HTMLElement,
  opts: { focus: boolean; onExit: () => void },
): Promise<() => void> {
  await fontReady();
  const live = lives.get(id) ?? create(conn, id, opts.onExit);
  live.shown = performance.now();
  container.append(live.el);
  if (!live.term.element) live.term.open(live.el);
  const ro = new ResizeObserver(() => fitSoon(live));
  ro.observe(container);
  live.fit.fit();
  if (opts.focus) live.term.focus();
  evict(id);
  return () => {
    ro.disconnect();
    live.el.remove();
  };
}

export function focus(id: number) {
  lives.get(id)?.term.focus();
}

/** The terminal ended: drop its emulator. */
export function dispose(id: number) {
  const live = lives.get(id);
  if (!live) return;
  lives.delete(id);
  live.detach();
  live.term.dispose();
  live.el.remove();
}

function create(conn: Conn, id: number, onExit: () => void): Live {
  watchTheme();
  const term = new Terminal({
    fontFamily: getComputedStyle(document.documentElement).getPropertyValue("--f-mono").trim(),
    fontSize: 12.5,
    lineHeight: 1.25,
    cursorBlink: true,
    cursorStyle: "bar",
    cursorInactiveStyle: "outline",
    scrollback: 5000,
    allowProposedApi: false,
    macOptionIsMeta: true,
    theme: theme(),
  });
  const fit = new FitAddon();
  term.loadAddon(fit);
  const el = document.createElement("div");
  el.className = "term-x";

  // Drawn-bytes accounting, per attach: a write queued before a reconnect mustn't count towards the next one.
  let epoch = 0;
  let drawn = 0;
  let acked = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const ack = () => {
    clearTimeout(timer);
    timer = undefined;
    if (drawn === acked) return;
    acked = drawn;
    conn.termAck(id, drawn);
  };

  const detach = conn.attachTerm(id, () => ({ cols: term.cols, rows: term.rows }), {
    attaching() {
      epoch++;
      drawn = acked = 0;
    },
    data(bytes) {
      const e = epoch;
      // `bytes` views the frame's buffer, which outlives this call: xterm may parse it a frame later.
      term.write(bytes, () => {
        if (e !== epoch) return;
        drawn += bytes.length;
        if (drawn - acked >= ACK_EVERY) ack();
        else timer ??= setTimeout(ack, ACK_AFTER_MS);
      });
    },
    // Through the write queue (RIS), so it lands after anything still being drawn, not before.
    replay: () => term.write("\x1bc"),
    exit() {
      dispose(id);
      onExit();
    },
  });

  term.onData((d) => conn.termInput(id, d));
  term.onResize(({ cols, rows }) => conn.termResize(id, cols, rows));
  // ⌘K clears, as in Terminal.app. Copy and paste go through the clipboard API rather than relying on the host's
  // Edit menu to fire native events at xterm's hidden textarea (the desktop webview doesn't always).
  term.attachCustomKeyEventHandler((e) => {
    if (e.type !== "keydown") return true;
    const key = e.key.toLowerCase();
    const mac = e.metaKey && !e.ctrlKey && !e.altKey;
    const other = e.ctrlKey && e.shiftKey && !e.metaKey && !e.altKey;
    if (mac && key === "k") {
      term.clear();
      return false;
    }
    // With nothing selected, ⌃C must still reach the shell as an interrupt, so only the shifted form is claimed.
    if ((mac || other) && key === "c" && term.hasSelection()) {
      e.preventDefault();
      void navigator.clipboard.writeText(term.getSelection()).catch(() => document.execCommand("copy"));
      return false;
    }
    if ((mac || other) && key === "v") {
      e.preventDefault();
      void navigator.clipboard
        .readText()
        .then((t) => t && term.paste(t))
        .catch(() => {});
      return false;
    }
    return true;
  });
  // Right-click selects the word under the pointer, as in most terminals.
  term.options.rightClickSelectsWord = true;

  const live: Live = { term, fit, el, detach, shown: 0 };
  lives.set(id, live);
  return live;
}

const pending = new Set<Live>();
function fitSoon(live: Live) {
  if (pending.size === 0) {
    requestAnimationFrame(() => {
      for (const l of pending) if (l.el.isConnected) l.fit.fit();
      pending.clear();
    });
  }
  pending.add(live);
}

function evict(current: number) {
  if (lives.size <= KEEP + 1) return;
  const oldest = [...lives.entries()].filter(([id]) => id !== current).sort((a, b) => a[1].shown - b[1].shown)[0];
  if (oldest) dispose(oldest[0]);
}

let fonts: Promise<unknown> | undefined;
/** xterm measures its cell once, on open: the font must be there by then. */
function fontReady() {
  fonts ??= document.fonts.load('12.5px "Fragment Mono"').catch(() => undefined);
  return fonts;
}

/** Colours come from tokens.css (the --t-* palette), so terminals follow light and dark like everything else. */
function theme(): ITheme {
  const css = getComputedStyle(document.documentElement);
  const v = (name: string) => css.getPropertyValue(name).trim();
  const ansi = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];
  const t: Record<string, string> = {
    background: v("--card"),
    foreground: v("--ink"),
    cursor: v("--ink"),
    cursorAccent: v("--card"),
    selectionBackground: rgba("--t-selection"),
    scrollbarSliderBackground: v("--line"),
    scrollbarSliderHoverBackground: v("--hair"),
    scrollbarSliderActiveBackground: v("--hair"),
  };
  for (const c of ansi) {
    t[c] = v(`--t-${c}`);
    t[`bright${c.charAt(0).toUpperCase()}${c.slice(1)}`] = v(`--t-bright-${c}`);
  }
  return t as ITheme;
}

/** xterm can't parse color-mix() or var(), which is what --t-selection is: let the browser resolve it, then read the pixel. */
function rgba(name: string): string {
  const probe = document.createElement("i");
  probe.style.color = `var(${name})`;
  document.body.append(probe);
  const resolved = getComputedStyle(probe).color;
  probe.remove();
  const ctx = document.createElement("canvas").getContext("2d", { willReadFrequently: true });
  if (!ctx) return resolved;
  ctx.clearRect(0, 0, 1, 1);
  ctx.fillStyle = resolved;
  ctx.fillRect(0, 0, 1, 1);
  const [r = 0, g = 0, b = 0, a = 0] = ctx.getImageData(0, 0, 1, 1).data;
  return `rgba(${r}, ${g}, ${b}, ${(a / 255).toFixed(3)})`;
}

function watchTheme() {
  if (themeWatch) return;
  themeWatch = true;
  const apply = () => {
    const t = theme();
    for (const l of lives.values()) l.term.options.theme = t;
  };
  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", apply);
  new MutationObserver(apply).observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
}
