import { createSignal, onSettled, type Accessor } from "solid-js";
import type { MediaCount } from "../bindings";
import { api } from "../lib/api-shim";

// Which games have a recording or clips, for every match row to read. One copy
// serves the page: it is loaded when the first row list mounts and kept fresh
// while any is on screen, however many rows ask.
const [counts, setCounts] = createSignal<ReadonlyMap<number, MediaCount>>(new Map());

let users = 0;
let unsubscribe: (() => void) | null = null;

/** Asks again, for a page that just changed what the library holds. */
export function refreshMediaCounts(): Promise<void> {
  return api
    .getMediaCounts()
    .then((list) => {
      setCounts(new Map((list ?? []).map((c) => [c.gameId, c])));
    })
    .catch(() => {});
}

/** The games with media, by game id; a game missing from it has none. */
export function useMediaCounts(): Accessor<ReadonlyMap<number, MediaCount>> {
  onSettled(() => {
    if (users++ === 0) {
      void refreshMediaCounts();
      unsubscribe = api.onRecordingReady(() => void refreshMediaCounts());
    }
    return () => {
      if (--users === 0) {
        unsubscribe?.();
        unsubscribe = null;
      }
    };
  });
  return counts;
}
