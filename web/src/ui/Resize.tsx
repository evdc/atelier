import { listWidth, saveListWidth, setListWidth } from "../lib/layout";

/** The drag handle on a list pane's right edge; sets the shared list width. */
export function Resize(props: { label: string }) {
  return (
    <div
      class="resize"
      role="separator"
      aria-orientation="vertical"
      aria-label={props.label}
      tabindex="0"
      onPointerDown={(e) => {
        const el = e.currentTarget;
        const x0 = e.clientX;
        const w0 = listWidth();
        el.setPointerCapture(e.pointerId);
        el.classList.add("drag");
        const move = (m: PointerEvent) => setListWidth(w0 + m.clientX - x0);
        const up = () => {
          el.classList.remove("drag");
          el.removeEventListener("pointermove", move);
          el.removeEventListener("pointerup", up);
          el.removeEventListener("pointercancel", up);
          saveListWidth();
        };
        el.addEventListener("pointermove", move);
        el.addEventListener("pointerup", up);
        el.addEventListener("pointercancel", up);
      }}
      onKeyDown={(e) => {
        if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
        e.preventDefault();
        setListWidth(listWidth() + (e.key === "ArrowRight" ? 16 : -16));
        saveListWidth();
      }}
    />
  );
}
