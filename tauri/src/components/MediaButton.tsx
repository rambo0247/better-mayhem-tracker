import { Show } from "solid-js";
import { useMediaCounts } from "../hooks/useMediaCounts";
import { viewerPath } from "../lib/recordings";
import { VideoIcon } from "./recordingIcons";

// The camera on a match row that opens the game's recording. It shows only for
// a game with a recording or clips, and carries the clip count. A link rather
// than a button so it can sit beside a row that is itself a button.
export default function MediaButton(props: { gameId: number; class?: string }) {
  const counts = useMediaCounts();
  const media = () => {
    const found = counts().get(props.gameId);
    return found && (found.clips > 0 || found.hasRecording) ? found : undefined;
  };
  const title = (clips: number, hasRecording: boolean) =>
    clips > 0
      ? `Watch ${clips} ${clips === 1 ? "clip" : "clips"}${hasRecording ? " and the full game" : ""}`
      : "Watch the full game";

  return (
    <Show when={media()}>
      {(found) => (
        <a
          href={`#${viewerPath(props.gameId)}`}
          title={title(found().clips, found().hasRecording)}
          aria-label={title(found().clips, found().hasRecording)}
          data-media-button
          class={[
            "font-display flex h-6 shrink-0 items-center gap-1 rounded-[3px] border border-lol-border bg-lol-raised/70 px-1.5 text-[12px] font-bold text-lol-text-bright transition-colors hover:border-lol-gold/60 hover:text-lol-gold-light",
            props.class ?? "",
          ]}
        >
          <VideoIcon class="h-3.5 w-3.5 text-lol-gold" />
          <Show when={found().clips > 0}>
            <span class="font-num">{found().clips}</span>
          </Show>
        </a>
      )}
    </Show>
  );
}
