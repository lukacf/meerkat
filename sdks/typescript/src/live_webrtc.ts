import type {
  LiveAssistantOutputAvailableParams,
  LiveAssistantPlaybackHintParams,
  LiveMediaHealthRequestedParams,
  LiveWebrtcAnswerParams,
  LiveWebrtcAnswerResult,
  WireLiveTransportBootstrap,
  WireLiveTransportBootstrapWebrtc,
} from "./generated/types.js";

export interface LiveWebrtcAnswerClient {
  liveWebrtcAnswer(params: LiveWebrtcAnswerParams): Promise<LiveWebrtcAnswerResult>;
}

export interface LiveWebrtcOfferDescription {
  readonly type?: string;
  readonly sdp?: string | null;
}

export interface LiveWebrtcPeerConnectionLike {
  createOffer(): Promise<LiveWebrtcOfferDescription>;
  setLocalDescription(description: LiveWebrtcOfferDescription): Promise<void>;
  setRemoteDescription(description: { type: "answer"; sdp: string }): Promise<void>;
}

export interface LiveWebrtcAudioConstraintOptions {
  readonly echoCancellation?: boolean;
  readonly noiseSuppression?: boolean;
  readonly autoGainControl?: boolean;
  readonly extraAudio?: Record<string, unknown>;
}

export function liveWebrtcAudioConstraints(
  options: LiveWebrtcAudioConstraintOptions = {},
): Record<string, unknown> {
  return {
    echoCancellation: options.echoCancellation ?? true,
    noiseSuppression: options.noiseSuppression ?? true,
    autoGainControl: options.autoGainControl ?? true,
    ...(options.extraAudio ?? {}),
  };
}

export function liveWebrtcMediaConstraints(
  options: LiveWebrtcAudioConstraintOptions = {},
): Record<string, unknown> {
  return {
    audio: liveWebrtcAudioConstraints(options),
    video: false,
  };
}

export function isLiveWebrtcBootstrap(
  transport: WireLiveTransportBootstrap,
): transport is WireLiveTransportBootstrapWebrtc {
  return transport.transport === "webrtc";
}

export async function answerLiveWebrtcOffer(
  client: LiveWebrtcAnswerClient,
  channelId: string,
  transport: WireLiveTransportBootstrapWebrtc,
  peerConnection: LiveWebrtcPeerConnectionLike,
): Promise<string> {
  const offer = await peerConnection.createOffer();
  if (offer.sdp == null || offer.sdp.length === 0) {
    throw new Error("RTCPeerConnection.createOffer() did not produce SDP");
  }
  await peerConnection.setLocalDescription(offer);
  return exchangeLiveWebrtcSdp(client, channelId, transport, peerConnection, offer.sdp);
}

async function exchangeLiveWebrtcSdp(
  client: LiveWebrtcAnswerClient,
  channelId: string,
  transport: WireLiveTransportBootstrapWebrtc,
  peerConnection: Pick<LiveWebrtcPeerConnectionLike, "setRemoteDescription">,
  offerSdp: string,
  signal?: AbortSignal,
): Promise<string> {
  const result = await client.liveWebrtcAnswer({
    channel_id: channelId,
    token: transport.token,
    offer_sdp: offerSdp,
  });
  signal?.throwIfAborted();
  if (!result.answer_sdp?.trim()) throw new Error("Missing WebRTC answer SDP");
  await peerConnection.setRemoteDescription({
    type: "answer",
    sdp: result.answer_sdp,
  });
  return result.answer_sdp;
}

/**
 * The playback a `live/assistant_playback_hint` notification asks for:
 * `duck` silences assistant audio that overlaps the user's speech (a barge-in),
 * `restore` plays it normally again.
 */
export type LiveAssistantPlaybackHint = "duck" | "restore";

/** The audio-param surface the playback gate drives (a Web Audio `AudioParam`). */
export interface LiveAudioParamLike {
  setTargetAtTime(target: number, startTime: number, timeConstant: number): unknown;
  cancelScheduledValues?(cancelTime: number): unknown;
}

/** A gain stage on the assistant's remote audio (a Web Audio `GainNode`). */
export interface LiveGainNodeLike {
  readonly gain: LiveAudioParamLike;
}

/** Assistant playback gain while ducked: silence. */
export const LIVE_ASSISTANT_PLAYBACK_DUCKED_GAIN = 0;
/** Assistant playback gain when restored. */
export const LIVE_ASSISTANT_PLAYBACK_UNITY_GAIN = 1;
/** Time constant of the gain change, in seconds (an audio-clock ramp, not a timer). */
export const LIVE_ASSISTANT_PLAYBACK_GAIN_TIME_CONSTANT_S = 0.01;

/**
 * Apply one `live/assistant_playback_hint` to the gain stage the client
 * places on the assistant's remote audio, before both its playback output
 * and any level measurement. The user then stops hearing the assistant as
 * soon as it overlaps their speech instead of when the provider yields and
 * the audio already in flight drains.
 *
 * `currentTime` is the audio context's clock (`AudioContext.currentTime`).
 */
export interface LiveAssistantPlaybackGateOptions {
  /**
   * Gain while ducked, 0 (silence, the default) to 1. A client that would
   * rather keep backchannel-time audio than enforce strict talk-over can
   * attenuate partially, for example 0.2.
   */
  readonly duckedGain?: number;
}

export function applyLiveAssistantPlaybackHint(
  node: LiveGainNodeLike,
  hint: LiveAssistantPlaybackHint,
  currentTime: number,
  options: LiveAssistantPlaybackGateOptions = {},
): void {
  const duckedGain = Math.min(
    LIVE_ASSISTANT_PLAYBACK_UNITY_GAIN,
    Math.max(0, options.duckedGain ?? LIVE_ASSISTANT_PLAYBACK_DUCKED_GAIN),
  );
  const target = hint === "duck" ? duckedGain : LIVE_ASSISTANT_PLAYBACK_UNITY_GAIN;
  node.gain.cancelScheduledValues?.(currentTime);
  node.gain.setTargetAtTime(target, currentTime, LIVE_ASSISTANT_PLAYBACK_GAIN_TIME_CONSTANT_S);
}

/**
 * A server-to-client `live/*` notification, as delivered to
 * {@link MeerkatClient.onLiveNotification} listeners.
 *
 * - `live/assistant_output_available`: an actionable playback handle.
 * - `live/media_health_requested`: answer with `liveMediaHealth`.
 * - `live/assistant_playback_hint`: barge-in duck/restore; apply it with
 *   {@link applyLiveAssistantPlaybackHint}. Purely advisory.
 */
export type LiveNotification =
  | { method: "live/assistant_output_available"; params: LiveAssistantOutputAvailableParams }
  | { method: "live/media_health_requested"; params: LiveMediaHealthRequestedParams }
  | { method: "live/assistant_playback_hint"; params: LiveAssistantPlaybackHintParams };

export type LiveNotificationListener = (notification: LiveNotification) => void;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Narrow one server notification to a {@link LiveNotification}. Returns
 * `undefined` for a method this SDK build does not know or a malformed
 * payload, so a newer server's notifications are ignored, never misread.
 */
export function parseLiveNotification(
  method: string,
  params: unknown,
): LiveNotification | undefined {
  if (!isRecord(params) || typeof params.channel_id !== "string") {
    return undefined;
  }
  const channel_id = params.channel_id;
  switch (method) {
    case "live/assistant_output_available":
      if (typeof params.output_id !== "string" || typeof params.content_index !== "number") {
        return undefined;
      }
      return {
        method,
        params: { channel_id, output_id: params.output_id, content_index: params.content_index },
      };
    case "live/media_health_requested":
      if (typeof params.output_id !== "string") {
        return undefined;
      }
      return { method, params: { channel_id, output_id: params.output_id } };
    case "live/assistant_playback_hint":
      if (params.hint !== "duck" && params.hint !== "restore") {
        return undefined;
      }
      return { method, params: { channel_id, hint: params.hint } };
    default:
      return undefined;
  }
}

// Structural browser types keep this module usable in Node without lib.dom.
interface CameraTrack {
  readonly kind: string;
  readonly readyState: string;
  stop(): void;
  addEventListener(type: "ended", listener: () => void): void;
  removeEventListener(type: "ended", listener: () => void): void;
}

interface VideoCodec {
  readonly mimeType: string;
}

interface VideoTransceiver {
  readonly currentDirection: string | null;
  readonly sender: { replaceTrack(track: CameraTrack | null): Promise<void> };
  setCodecPreferences(codecs: VideoCodec[]): void;
}

export interface GptLiveVideoPeer
  extends Pick<LiveWebrtcPeerConnectionLike, "createOffer" | "setRemoteDescription"> {
  readonly localDescription: LiveWebrtcOfferDescription | null;
  readonly iceGatheringState: string;
  addEventListener(type: "icegatheringstatechange", listener: () => void): void;
  removeEventListener(type: "icegatheringstatechange", listener: () => void): void;
  addTransceiver(kind: "video", init: { direction: "sendonly" }): VideoTransceiver;
  setLocalDescription(description: { type: "offer"; sdp: string }): Promise<void>;
}

export interface GptLiveVideoOptions {
  /** The host's explicit choice for this channel. Never sent to live/open. */
  readonly model: "gpt-live-1.2";
  /** RTCRtpSender.getCapabilities("video")?.codecs from the browser. */
  readonly codecs: readonly VideoCodec[];
  /** Abort on hangup, transport loss, or channel replacement. */
  readonly signal: AbortSignal;
  /** Resolve only for the same started session. Observe the signal while waiting. */
  waitUntilReady(channelId: string, signal: AbortSignal): Promise<void>;
}

export interface GptLiveVideo {
  /** False if the browser lacks H.264, the answer declined video, or the call ended. */
  readonly available: boolean;
  readonly sharing: boolean;
  /** Call from a user action with navigator.mediaDevices. */
  startCamera(mediaDevices: {
    getUserMedia(constraints: { audio: false; video: true }): Promise<{ getTracks(): CameraTrack[] }>;
  }): Promise<void>;
  stopCamera(): Promise<void>;
  /** Releases only this video sender. The caller owns the microphone and peer. */
  close(): Promise<void>;
}

function waitForIce(peer: GptLiveVideoPeer, signal: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    const cleanup = () => {
      clearTimeout(timeout);
      peer.removeEventListener("icegatheringstatechange", check);
      signal.removeEventListener("abort", abort);
    };
    const check = () => {
      if (peer.iceGatheringState === "complete") {
        cleanup();
        resolve();
      }
    };
    const abort = () => {
      cleanup();
      reject(signal.reason);
    };
    const timeout = setTimeout(() => {
      cleanup();
      reject(new Error("Timed out gathering WebRTC ICE candidates"));
    }, 10_000);
    peer.addEventListener("icegatheringstatechange", check);
    signal.addEventListener("abort", abort);
    if (signal.aborted) abort();
    else check();
  });
}

/**
 * Opt in on a fresh peer with microphone audio and the call's event channel
 * already attached. Negotiate a sender without opening the camera. The
 * returned controller belongs exclusively to this peer and channel.
 */
export async function answerGptLiveVideoOffer(
  client: LiveWebrtcAnswerClient,
  channelId: string,
  transport: WireLiveTransportBootstrapWebrtc,
  peer: GptLiveVideoPeer,
  options: GptLiveVideoOptions,
): Promise<GptLiveVideo> {
  const { signal } = options;
  signal.throwIfAborted();
  if (options.model !== "gpt-live-1.2") throw new Error("Video requires a GPT Live 1.2 host");
  const h264 = options.codecs.filter(codec => codec.mimeType.toLowerCase() === "video/h264");
  const video = h264.length ? peer.addTransceiver("video", { direction: "sendonly" }) : undefined;
  video?.setCodecPreferences(h264);
  const offer = await peer.createOffer();
  signal.throwIfAborted();
  if (!offer.sdp?.trim()) throw new Error("Missing WebRTC offer SDP");
  await peer.setLocalDescription({ type: "offer", sdp: offer.sdp });
  await waitForIce(peer, signal);
  signal.throwIfAborted();
  const sdp = peer.localDescription?.sdp;
  if (!sdp?.trim()) throw new Error("Missing gathered WebRTC offer SDP");
  await exchangeLiveWebrtcSdp(client, channelId, transport, peer, sdp, signal);
  signal.throwIfAborted();
  await options.waitUntilReady(channelId, signal);
  signal.throwIfAborted();
  return cameraController(video, signal);
}

function cameraController(video: VideoTransceiver | undefined, signal: AbortSignal): GptLiveVideo {
  let closed = false;
  let request: symbol | undefined;
  let camera: CameraTrack | undefined;
  let sharing = false;
  // Sequence detach after a pending attach, including across stop/start races.
  let pending = Promise.resolve();
  function replace(track: CameraTrack | null) {
    const change = pending.then(() => video?.sender.replaceTrack(track));
    pending = change.catch(() => {});
    return change;
  }
  function ended() {
    void stop();
  }
  function stop() {
    request = undefined;
    sharing = false;
    if (!camera) return pending;
    camera.removeEventListener("ended", ended);
    camera.stop();
    camera = undefined;
    // Even a closed peer which refuses detachment has no live capture left.
    void replace(null);
    return pending;
  }
  function close() {
    closed = true;
    signal.removeEventListener("abort", close);
    return stop();
  }
  signal.addEventListener("abort", close);
  const available = () => !closed && video?.currentDirection === "sendonly";
  return {
    get available() {
      return available();
    },
    get sharing() {
      return sharing;
    },
    async startCamera(mediaDevices) {
      if (!available() || request) throw new Error("Camera unavailable or already requested");
      const attempt = Symbol();
      request = attempt;
      try {
        const stream = await mediaDevices.getUserMedia({ audio: false, video: true });
        const tracks = stream.getTracks();
        const track = tracks.find(t => t.kind === "video" && t.readyState === "live");
        for (const other of tracks) if (other !== track) other.stop();
        if (!track) throw new Error("No live camera track");
        if (request !== attempt || !available()) {
          track.stop();
          throw new Error("Camera request cancelled");
        }
        camera = track;
        track.addEventListener("ended", ended);
        await replace(track);
        if (request !== attempt || track.readyState !== "live" || !available()) {
          throw new Error("Camera request cancelled");
        }
        sharing = true;
      } catch (error) {
        if (request === attempt) await stop();
        throw error;
      }
    },
    stopCamera: stop,
    close,
  };
}
