/** Device choices are local to an activated peer. No IDs or labels enter the RPC layer. */
type Device = Pick<MediaDeviceInfo, "deviceId" | "label">;
type DeviceKind = "microphone" | "speaker";

export interface AudioDeviceSnapshot {
  readonly microphoneDevices?: readonly Device[];
  readonly speakerDevices?: readonly Device[];
  readonly microphoneDeviceId?: string;
  readonly speakerDeviceId?: string;
  readonly audioDeviceError?: string | null;
  readonly audioDevicePending?: boolean;
}

export const NO_AUDIO_DEVICES: AudioDeviceSnapshot = {
  microphoneDevices: undefined, speakerDevices: undefined,
  microphoneDeviceId: undefined, speakerDeviceId: undefined,
  audioDeviceError: null, audioDevicePending: false,
};

export type AudioDevices = Pick<MediaDevices, "enumerateDevices" | "addEventListener" | "removeEventListener">;

interface ActiveAudio {
  readonly channelId: string;
  readonly peer: RTCPeerConnection;
  readonly context: AudioContext & { readonly sinkId?: unknown; setSinkId?(id: string): Promise<void> };
  readonly devices: AudioDevices;
  readonly microphone: AnalyserNode;
  readonly capture: (deviceId: string) => Promise<MediaStream>;
  stream(): MediaStream;
  adopt(stream: MediaStream, source: MediaStreamAudioSourceNode): void;
  current(): boolean;
  publish(patch: AudioDeviceSnapshot): void;
  microphoneLost(): void;
}

/** Keep playback on the AudioContext's gain/duck path. The HTML audio element is muted. */
export function watchAudioDevices(host: ActiveAudio) {
  const { devices, context, peer } = host;
  let closed = false;
  let revision = 0;
  let pending = false;
  let cancelCapture: (() => void) | undefined;
  let microphones: Device[] = [];
  let speakers: Device[] = [];
  const current = () => !closed && host.current();
  const input = () => host.stream().getAudioTracks()[0];
  const inputId = () => input()?.getSettings?.().deviceId;
  const outputId = () => (typeof context.sinkId === "string" && context.sinkId) || "default";
  const sender = () => peer.getSenders?.().find(candidate => candidate.track === input());

  async function refresh() {
    const requested = ++revision;
    try {
      const list = await devices.enumerateDevices();
      if (!current() || revision !== requested) return;
      const choices = (kind: MediaDeviceKind) => list
        .filter(device => device.kind === kind && device.deviceId)
        .map(({ deviceId, label }) => ({ deviceId, label }));
      microphones = sender()?.replaceTrack ? choices("audioinput") : [];
      speakers = typeof context.setSinkId === "function" ? choices("audiooutput") : [];
      if (speakers.length && !speakers.some(device => device.deviceId === "default")) {
        speakers.unshift({ deviceId: "default", label: "System default" });
      }
      host.publish({
        microphoneDevices: microphones, speakerDevices: speakers,
        microphoneDeviceId: inputId(), speakerDeviceId: outputId(),
      });
    } catch {
      // A browser can allow capture while withholding device discovery.
      if (!current() || revision !== requested) return;
      microphones = [];
      speakers = [];
      host.publish({ microphoneDevices: [], speakerDevices: [] });
    }
  }

  async function switchMicrophone(deviceId: string) {
    const outgoing = sender();
    if (!outgoing) throw new Error();
    const next = await host.capture(deviceId);
    for (const track of next.getTracks()) track.enabled = false;
    let source: MediaStreamAudioSourceNode | undefined;
    // A pending replaceTrack can outlive close, bfcache, or channel replacement.
    const release = () => {
      for (const track of next.getTracks()) track.stop();
      source?.disconnect();
    };
    cancelCapture = release;
    try {
      if (!current()) return;
      const [track] = next.getAudioTracks();
      if (!track || next.getTracks().length !== 1 || next.active === false) throw new Error();
      // Verify the audio graph can accept the gated input before switching the sender.
      source = context.createMediaStreamSource(next);
      source.connect(host.microphone);
      await outgoing.replaceTrack(track);
      if (!current()) return;
      cancelCapture = undefined;
      host.adopt(next, source);
      // The track may have ended while the async sender was switching.
      if (track.readyState === "ended") host.microphoneLost();
    } finally {
      if (cancelCapture === release) {
        cancelCapture = undefined;
        release();
      }
    }
  }

  devices.addEventListener?.("devicechange", refresh);
  context.addEventListener?.("sinkchange", refresh);
  void refresh();

  return {
    async select(kind: DeviceKind, channelId: string, deviceId: string) {
      const choices = kind === "microphone" ? microphones : speakers;
      if (!current() || channelId !== host.channelId || pending ||
        !choices.some(device => device.deviceId === deviceId) ||
        deviceId === (kind === "microphone" ? inputId() : outputId())) return;
      pending = true;
      host.publish({ audioDevicePending: true, audioDeviceError: null });
      try {
        if (!current()) return;
        if (kind === "microphone") {
          await switchMicrophone(deviceId);
        } else {
          await context.setSinkId!(deviceId === "default" ? "" : deviceId);
        }
        if (current()) host.publish({ microphoneDeviceId: inputId(), speakerDeviceId: outputId() });
      } catch {
        if (current()) host.publish({
          audioDeviceError: `Could not switch ${kind}. Check device access and try again.`,
        });
      } finally {
        pending = false;
        if (current()) host.publish({ audioDevicePending: false });
      }
    },
    close() {
      closed = true;
      devices.removeEventListener?.("devicechange", refresh);
      context.removeEventListener?.("sinkchange", refresh);
      cancelCapture?.();
      cancelCapture = undefined;
    },
  };
}
