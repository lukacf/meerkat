import assert from "node:assert/strict";
import { test } from "node:test";
import {
  answerGptLiveVideoOffer,
  answerLiveWebrtcOffer,
  liveWebrtcMediaConstraints,
} from "@rkat/sdk/live-webrtc";

test("the browser subpath exposes the standalone helpers also exported by the Node SDK", async () => {
  const root = await import("@rkat/sdk");
  assert.notEqual(import.meta.resolve("@rkat/sdk/live-webrtc"), import.meta.resolve("@rkat/sdk"));
  assert.equal(answerGptLiveVideoOffer, root.answerGptLiveVideoOffer);
  assert.equal(answerLiveWebrtcOffer, root.answerLiveWebrtcOffer);
  assert.equal(liveWebrtcMediaConstraints, root.liveWebrtcMediaConstraints);
});

const transport = { transport: "webrtc", answer_method: "live/webrtc/answer", token: "ticket" };
const codec = { mimeType: "video/H264", clockRate: 90000, sdpFmtpLine: "packetization-mode=1" };
const offer = "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\n";
const gathered = offer + "m=video 9 UDP/TLS/RTP/SAVPF 98\r\na=sendonly\r\na=rtpmap:98 H264/90000\r\na=candidate:test\r\n";

function deferred() {
  let resolve;
  const promise = new Promise(done => { resolve = done; });
  return { resolve, promise };
}

function fixture() {
  const controller = new AbortController();
  const calls = [];
  const tracks = [];
  const video = {
    currentDirection: null,
    setCodecPreferences(codecs) { calls.push(["codecs", codecs]); },
    sender: { async replaceTrack(track) { tracks.push(track); } },
  };
  const peer = Object.assign(new EventTarget(), {
    iceGatheringState: "complete",
    addTransceiver(kind, init) {
      calls.push(["add", kind, init.direction]);
      return video;
    },
    async createOffer() { calls.push("offer"); return { type: "offer", sdp: offer }; },
    async setLocalDescription(desc) {
      calls.push(["local", desc]);
      this.localDescription = { sdp: calls.some(call => call[0] === "add") ? gathered : offer };
    },
    async setRemoteDescription(desc) {
      calls.push(["remote", desc]);
      video.currentDirection = "sendonly";
    },
  });
  const client = {
    async liveWebrtcAnswer(params) {
      calls.push(["answer", params]);
      return { answer_sdp: "answer" };
    },
  };
  const options = {
    model: "gpt-live-1.2",
    codecs: [{ mimeType: "video/VP8" }, codec],
    signal: controller.signal,
    async waitUntilReady(channel, signal) {
      assert.equal(signal, controller.signal);
      calls.push(["ready", channel]);
    },
  };
  const open = () => answerGptLiveVideoOffer(client, "channel", transport, peer, options);
  return { controller, calls, tracks, video, peer, client, options, open };
}

function camera() {
  const track = Object.assign(new EventTarget(), {
    kind: "video",
    readyState: "live",
    stop() { this.readyState = "ended"; },
  });
  const stream = { getTracks: () => [track] };
  return {
    track, stream,
    async getUserMedia(constraints) {
      assert.deepEqual(constraints, { audio: false, video: true });
      return stream;
    },
  };
}

test("existing audio callers never negotiate or request video", async () => {
  const { calls, client, peer } = fixture();
  assert.equal(liveWebrtcMediaConstraints().video, false);
  assert.equal(await answerLiveWebrtcOffer(client, "channel", transport, peer), "answer");
  assert.equal(calls[0], "offer");
  assert.equal(calls[2][1].offer_sdp, offer);
});

test("H.264 precedes the offer, gathered SDP is sent once, readiness follows the answer", async () => {
  const { calls, tracks, peer, open, options } = fixture();
  peer.iceGatheringState = "gathering";
  const ready = deferred();
  const wait = options.waitUntilReady;
  options.waitUntilReady = async (...args) => { await wait(...args); return ready.promise; };
  let returned = false;
  const opening = open().then(video => { returned = true; return video; });
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(calls, [
    ["add", "video", "sendonly"], ["codecs", [codec]], "offer",
    ["local", { type: "offer", sdp: offer }],
  ]);
  peer.iceGatheringState = "complete";
  peer.dispatchEvent(new Event("icegatheringstatechange"));
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(calls.slice(4), [
    ["answer", { channel_id: "channel", token: "ticket", offer_sdp: gathered }],
    ["remote", { type: "answer", sdp: "answer" }], ["ready", "channel"],
  ]);
  assert.equal(returned, false);
  ready.resolve();
  const video = await opening;
  assert.equal(video.available, true);
  assert.equal(video.sharing, false);
  assert.deepEqual(tracks, []);
  const first = camera();
  await video.startCamera(first);
  assert.equal(video.sharing, true);
  await video.stopCamera();
  assert.equal(first.track.readyState, "ended");
  const second = camera();
  await video.startCamera(second);
  second.track.dispatchEvent(new Event("ended"));
  assert.equal(video.sharing, false);
  await video.close();
  assert.deepEqual(tracks, [first.track, null, second.track, null]);
  assert.equal(calls.length, 7);
});

test("no video offer on earlier models and no camera on declined or unsupported video", async () => {
  const earlier = fixture();
  earlier.options.model = "gpt-live-1.1";
  await assert.rejects(earlier.open(), /1\.2/);
  assert.deepEqual(earlier.calls, []);
  for (const mode of ["declined", "unsupported"]) {
    const { peer, options, open } = fixture();
    if (mode === "declined") peer.setRemoteDescription = async () => {};
    else options.codecs = [{ mimeType: "video/VP8" }];
    const video = await open();
    assert.equal(video.available, false);
    await assert.rejects(video.startCamera({ getUserMedia: assert.fail }), /unavailable/);
    await video.close();
  }
});

test("cancellation during ICE or RPC does not apply a late answer", async () => {
  for (const stage of ["ice", "rpc"]) {
    const { controller, calls, client, peer, open } = fixture();
    const answer = deferred();
    if (stage === "ice") peer.iceGatheringState = "gathering";
    else client.liveWebrtcAnswer = () => answer.promise;
    const opening = open();
    await new Promise(resolve => setImmediate(resolve));
    controller.abort();
    answer.resolve({ answer_sdp: "late" });
    await assert.rejects(opening, { name: "AbortError" });
    assert.equal(calls.length, 4);
  }
});

test("denied permission and sender failure release the camera and allow retry", async () => {
  const { open, video, controller } = fixture();
  const session = await open();
  await assert.rejects(session.startCamera({
    async getUserMedia() { throw new Error("denied"); },
  }), /denied/);
  const first = camera();
  video.sender.replaceTrack = async () => { throw new Error("sender failed"); };
  await assert.rejects(session.startCamera(first), /sender failed/);
  assert.equal(first.track.readyState, "ended");
  assert.equal(session.sharing, false);
  video.sender.replaceTrack = async () => {};
  const second = camera();
  await session.startCamera(second);
  controller.abort();
  assert.equal(second.track.readyState, "ended");
  assert.equal(session.available, false);
  await session.close();
});

test("a late permission grant after hangup releases the track without sending it", async () => {
  const { open, tracks, controller } = fixture();
  const session = await open();
  const permission = deferred();
  const starting = session.startCamera({ getUserMedia: () => permission.promise });
  await assert.rejects(session.startCamera({ getUserMedia: assert.fail }), /already requested/);
  controller.abort();
  const late = camera();
  permission.resolve(late.stream);
  await assert.rejects(starting, /cancelled/);
  assert.equal(late.track.readyState, "ended");
  assert.deepEqual(tracks, []);
});

test("close stops capture immediately and detaches after an in-flight replaceTrack", async () => {
  const { open, tracks, video } = fixture();
  const attaching = deferred();
  video.sender.replaceTrack = async track => {
    tracks.push(track);
    if (track) await attaching.promise;
  };
  const session = await open();
  const device = camera();
  const starting = session.startCamera(device);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(tracks, [device.track]);
  const closing = session.close();
  assert.equal(device.track.readyState, "ended");
  attaching.resolve();
  await assert.rejects(starting, /cancelled/);
  await closing;
  assert.equal(session.sharing, false);
  assert.deepEqual(tracks, [device.track, null]);
});

test("external track acquisition is scoped to one share and never changes the microphone", async () => {
  const { open, tracks, controller } = fixture();
  const session = await open();
  const first = camera().track;
  const second = camera().track;
  let firstSignal, secondSignal;
  await session.startVideo(async signal => { firstSignal = signal; return first; });
  await assert.rejects(session.startVideo(assert.fail), /already requested/);
  assert.equal(firstSignal.aborted, false);
  await session.stopCamera();
  assert.equal(firstSignal.aborted, true);
  assert.equal(first.readyState, "ended");
  await session.startVideo(async signal => { secondSignal = signal; return second; });
  controller.abort();
  await session.close();
  assert.equal(secondSignal.aborted, true);
  assert.deepEqual(tracks, [first, null, second, null]);
});

test("aborted remote acquisition cannot replace a newer source even if it responds late", async () => {
  const { open, tracks } = fixture();
  const session = await open();
  const delayed = deferred();
  const old = camera().track;
  const next = camera().track;
  let lease;
  const starting = session.startVideo(signal => { lease = signal; return delayed.promise; });
  await session.stopCamera();
  assert.equal(lease.aborted, true);
  await session.startVideo(async () => next);
  delayed.resolve(old);
  await assert.rejects(starting, /cancelled/);
  assert.equal(old.readyState, "ended");
  assert.deepEqual(tracks, [next]);
  assert.equal(session.sharing, true);
  next.dispatchEvent(new Event("ended"));
  assert.equal(session.sharing, false);
  await session.close();
});

test("a non-video track never reaches the negotiated sender", async () => {
  const { open, tracks } = fixture();
  const session = await open();
  const invalid = camera().track;
  invalid.kind = "audio";
  await assert.rejects(session.startVideo(async () => invalid), /No live camera track/);
  assert.equal(invalid.readyState, "ended");
  assert.deepEqual(tracks, []);
  await session.close();
});

test("failed codec configuration retires the transceiver without opening the camera", async () => {
  const { video, open } = fixture();
  let retired = 0;
  video.setCodecPreferences = () => { throw new Error("unsupported codec"); };
  video.stop = () => { retired++; };
  const session = await open();
  assert.equal(retired, 1);
  assert.equal(session.available, false);
  await assert.rejects(session.startVideo(assert.fail), /unavailable/);
  await session.close();
});
