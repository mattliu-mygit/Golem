import { createSignal, onSettled } from "solid-js";

/**
 * Whether a view is too narrow for a side column beside a readable one, as in Prompting Time's
 * plugin pane in a small window, so the column folds to its rail rather than squeezing the view
 * until its text breaks a word per line; Whooper's page folds its file list the same way. `opened`
 * is whether the user unfolded the column while it was narrow, which keeps it open until the user
 * folds it or the view widens again. `observe` takes the view's element.
 */
export function createNarrowFold(minRem: number) {
  const [narrow, setNarrow] = createSignal(false);
  const [opened, setOpened] = createSignal(false);
  let box: HTMLElement | undefined;
  onSettled(() => {
    if (!box) return;
    const observer = new ResizeObserver((entries) => {
      const width = entries[entries.length - 1]?.contentRect.width ?? 0;
      // A hidden view measures 0; keep its fold.
      if (width === 0) return;
      const now = width < minRem * (parseFloat(getComputedStyle(document.documentElement).fontSize) || 16);
      setNarrow(now);
      if (!now) setOpened(false);
    });
    observer.observe(box);
    return () => observer.disconnect();
  });
  return {
    narrow,
    /** Whether the user unfolded the column while the view is narrow. */
    opened: () => narrow() && opened(),
    /** Opens or folds the column while the view is narrow. */
    setOpened,
    observe: (element: HTMLElement) => {
      box = element;
    },
  };
}
