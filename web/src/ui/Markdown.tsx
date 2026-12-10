import { useFollow } from "./Links";
import { renderMarkdown } from "./mdrender";

/** Renders a *finished* message once. Items are immutable, so the HTML is computed a single time per mount.
 *  `project` is where `at://` addresses in the text resolve. */
export function Markdown(props: { text: string; project?: string }) {
  const follow = useFollow();
  // Links must never navigate the app window (Tauri); open them in a new context instead.
  const onClick = (e: MouseEvent) => {
    const a = (e.target as Element).closest?.("a");
    if (!a) return;
    e.preventDefault();
    if (a.dataset.at) {
      if (props.project) follow(a.dataset.at, props.project);
    } else window.open(a.href, "_blank", "noreferrer");
  };
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Enter" && (e.target as HTMLElement).matches?.("a[data-at]"))
      (e.target as HTMLElement).click();
  };
  // eslint-disable-next-line solid/no-innerhtml -- sanitized by renderMarkdown (raw HTML escaped, link schemes allowlisted)
  return (
    <div
      class="body md"
      innerHTML={renderMarkdown(props.text)}
      onClick={onClick}
      onKeyDown={onKey}
    />
  );
}
