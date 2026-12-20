import {
  prepareGptLiveCamera, waitForLiveWebrtcIce, type GptLiveVideo,
} from "../../../../sdks/typescript/src/live_webrtc";
import type { VoiceSessionEnvironment } from "./voice-session";

/** Preparing a transport never opens a call, fetches context or accesses a device. */
export interface InstantConnectCapability {
  readonly webrtcCamera: boolean;
}

type Preparation = {
  readonly identity: string;
  readonly webrtcCamera: boolean;
  readonly abort: AbortController;
  readonly peer: RTCPeerConnection;
  readonly channel: RTCDataChannel;
  readonly sender: RTCRtpSender;
  readonly camera?: GptLiveVideo;
};

export type PreparedVoicePeer = Preparation & {
  readonly preparationId: string;
  readonly startup?: "automatic";
  readonly offerSdp: string;
  readonly answerSdp: string;
  readonly expiresAt: number;
};

type Slot =
  | { phase: "preparing"; value: Preparation }
  | { phase: "ready"; value: PreparedVoicePeer };

const PREPARE_TIMEOUT_MS = 15_000;
// Never retain an idle peer indefinitely or apply a ticket on its expiry boundary.
const MAX_IDLE_MS = 90_000;
const EXPIRY_MARGIN_MS = 2_000;

/**
 * At most one unconnected peer per controller. Its answer is private to the
 * originating peer and never appears in a React snapshot. On take, ownership
 * passes to the normal call lifecycle, including its mute and teardown gates.
 */
export function createInstantConnect(
  env: Pick<VoiceSessionEnvironment, "createPeerConnection" | "camera" | "now" | "setTimeout" | "clearTimeout" | "rpc">,
  onCameraChange: (peer: RTCPeerConnection) => void,
) {
  let slot: Slot | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;

  function detach() {
    if (timer !== undefined) env.clearTimeout(timer);
    timer = undefined;
    const value = slot?.value;
    slot = undefined;
    if (!value) return;
    value.peer.oniceconnectionstatechange = value.peer.onconnectionstatechange = value.peer.ontrack = null;
    value.channel.onclose = value.channel.onerror = value.channel.onmessage = null;
  }

  function discard() {
    const value = slot?.value;
    detach();
    if (!value) return;
    value.abort.abort();
    value.channel.close();
    value.peer.close();
  }

  async function prepare(identity: string, capability: InstantConnectCapability) {
    const { webrtcCamera } = capability;
    if (slot?.value.identity === identity && slot.value.webrtcCamera === webrtcCamera) return;
    discard();
    let peer: RTCPeerConnection | undefined;
    const abort = new AbortController();
    const { signal } = abort;
    try {
      peer = env.createPeerConnection();
      const original = peer;
      const channel = peer.createDataChannel("oai-events");
      const { sender } = peer.addTransceiver("audio", { direction: "sendrecv" });
      if (typeof sender.replaceTrack !== "function") throw new Error("Cannot attach microphone");
      const camera = webrtcCamera && env.camera
        ? prepareGptLiveCamera(peer, env.camera.codecs(), signal, () => onCameraChange(original))
        : undefined;
      const value = { identity, webrtcCamera, abort, peer, channel, sender, camera };
      slot = { phase: "preparing", value };
      const cancel = () => { if (slot?.value.peer === original) discard(); };
      timer = env.setTimeout(cancel, PREPARE_TIMEOUT_MS);
      // Before the user clicks, there is no remote description. No track or
      // message belongs to this preparation. Install call handlers on take.
      peer.ontrack = ({ track }) => { track.stop(); cancel(); };
      channel.onmessage = channel.onclose = channel.onerror = cancel;
      peer.onconnectionstatechange = peer.oniceconnectionstatechange = () => {
        const states = [original.connectionState, original.iceConnectionState];
        if (states.some(state => state === "failed" || state === "closed" || state === "disconnected")) cancel();
      };
      const offer = await peer.createOffer();
      signal.throwIfAborted();
      await peer.setLocalDescription(offer);
      await waitForLiveWebrtcIce(peer, signal);
      signal.throwIfAborted();
      const offerSdp = peer.localDescription?.sdp;
      if (!offerSdp?.trim()) return cancel();
      const result = await env.rpc("meta/console/voice/prepare", {
        identity, offer_sdp: offerSdp,
      }, PREPARE_TIMEOUT_MS, signal);
      signal.throwIfAborted();
      if (!result || typeof result !== "object" || Array.isArray(result)) return cancel();
      const { preparation_id: preparationId, answer_sdp: answerSdp, expires_at: expires, startup: mode } =
        result as Record<string, unknown>;
      if (mode !== undefined && mode !== "automatic") return cancel();
      const startup = mode === "automatic" ? mode : undefined;
      if (typeof preparationId !== "string" || !preparationId.trim() ||
        typeof answerSdp !== "string" || !answerSdp.trim() ||
        typeof expires !== "number" || !Number.isSafeInteger(expires) || !Number.isSafeInteger(expires * 1000)) return cancel();
      const now = env.now();
      const expiresAt = Math.min(now + MAX_IDLE_MS, expires * 1000 - EXPIRY_MARGIN_MS);
      if (expiresAt <= now) return cancel();
      env.clearTimeout(timer);
      slot = { phase: "ready", value: { ...value, preparationId, offerSdp, answerSdp, expiresAt, startup } };
      timer = env.setTimeout(cancel, expiresAt - now);
    } catch {
      // Older hosts, unsupported transceivers and network failures all leave
      // the ordinary on-demand path intact. Never log a ticket or SDP.
      if (slot?.value.abort === abort) discard();
      else if (!signal.aborted) {
        abort.abort();
        peer?.close();
      }
    }
  }

  function take(identity: string): PreparedVoicePeer | undefined {
    if (slot?.phase !== "ready" || slot.value.identity !== identity || env.now() >= slot.value.expiresAt) {
      discard();
      return undefined;
    }
    const value = slot.value;
    detach();
    return value;
  }

  return { prepare, discard, take };
}
