/** Moves an element to the end of <body>, so a full-window overlay isn't clipped by the
 *  pane it was opened from (panes are layout containers). */
export function portal(node: HTMLElement) {
  document.body.appendChild(node);
  return {
    destroy() {
      node.remove();
    },
  };
}
