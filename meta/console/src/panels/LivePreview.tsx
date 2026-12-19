import React from "react";
import type { LiveSpeechItem } from "../lib/voice-session";
import { Icon } from "../icon";

/** Never open, clone, stop or persist a track here. The session owns its lifetime.
 * Switching views only attaches the existing outbound stream to a muted element. */
function PreviewVideo({ stream, label }: { stream: MediaStream; label: string }) {
  const ref = React.useRef<HTMLVideoElement>(null);
  React.useLayoutEffect(() => {
    const video = ref.current;
    if (!video) return;
    video.srcObject = stream;
    return () => { video.srcObject = null; };
  }, [stream]);
  return <video ref={ref} aria-label={label} muted playsInline autoPlay disablePictureInPicture />;
}

function Caption({ item }: { item: LiveSpeechItem }) {
  const [expired, setExpired] = React.useState(false);
  React.useEffect(() => {
    setExpired(false);
    const timer = window.setTimeout(() => setExpired(true), 6000);
    return () => window.clearTimeout(timer);
  }, [item.text, item.itemId, item.speaker]);
  // The transcript owns accessibility announcements and preserves the entire
  // caption while the preview follows the newest lines only.
  if (expired) return null;
  return (
    <div className="voice-preview__caption" aria-hidden="true">
      <Icon name="i-voice" />
      <div>
        <div className="voice-preview__who">{item.speaker === "assistant" ? "Assistant" : "You"} · Live caption</div>
        <div className="voice-preview__tail"><span dir="auto">{item.text}</span></div>
      </div>
    </div>
  );
}

export function LivePreview({
  stream,
  source,
  caption,
}: {
  stream: MediaStream;
  source: string;
  caption?: LiveSpeechItem;
}) {
  return (
    <div className="voice-preview">
      <PreviewVideo stream={stream} label={`Outgoing video preview · ${source}`} />
      <div className="voice-preview__source">
        <strong>Sending to GPT Live</strong>
        <span dir="auto" title={source}>{source}</span>
      </div>
      {caption?.text && <Caption item={caption} />}
    </div>
  );
}
