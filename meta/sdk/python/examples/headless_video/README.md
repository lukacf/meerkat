# Add a headless camera to an existing Live WebRTC call

This optional example adapts a device host's latest BGR image to a send-only
H.264 track. A robot application can reuse the connection that already owns
its camera. Its microphone, speaker and interruption handling stay on the same
WebRTC peer. An application using WebSocket audio needs to move that audio leg
to a new WebRTC call first.

## Try it locally

Run from this directory. The test uses two local peers, synthetic color bars
and silent audio. It requires no credentials, camera, gateway or STUN server.

```sh
PYTHONPATH=../.. uv run --no-project --python 3.12 \
  --with aiortc==1.17.2 --with av==19.1.0 --with numpy==2.5.5 \
  python -m unittest -v loopback
```

## Connect the existing playback owner

On a gateway built with `openai-live`, select GPT Live 1.2. A continuous
speaker without exact per-output measurements should use the unmeasured
transcript policy. Keep speaker activation gated. Never acknowledge playback
based on elapsed time. The application still decides when to share.

```python
builder = Meta.builder().openai_live(
    config, webrtc_camera=True, playback_policy="provider_managed_unmeasured"
)
```

```python
from meerkat_meta import (
    LiveExecutionIdentityV1,
    OPENAI_GPT_LIVE_PUBLIC_CLIENT_CONTEXT_PROFILE_ID,
)

profile = LiveExecutionIdentityV1(
    profile_id=OPENAI_GPT_LIVE_PUBLIC_CLIENT_CONTEXT_PROFILE_ID
)
connection = await handle.live_connect(
    identity, profile, playback_owner, transport="webrtc"
)
```

The SDK selects WebRTC automatically for this profile. The example spells it
out so older SDKs also send the required transport field.

1. In `prepare(pending)`, after installing gated audio and the event channel,
   run `camera = CameraTrack(peer, pending.channel_id, current_lease)` before
   creating the offer. Keep this track on the owner. If H.264 is unavailable,
   skip video. Keep the usual `accept_answer` flow.
2. In `activate(active)`, after confirming readiness for this session, call
   `camera.activate(active)`. Enable the share control when `camera.available`.
   Activation alone reads no frames.
3. On explicit selection call `camera.select(lease)`. The host's synchronous
   `current_lease()` returns the **same** `CameraLease` object only while the
   authenticated caller, channel, generation and selected source remain
   authorized. Otherwise it returns `None`. Issue a new object for each grant.
   Never accept grant fields from requests. Replace a source by selecting its
   new lease on the same track.
4. On stop, source loss or revocation, call `camera.pause()` immediately and
   release the host subscription. Sharing stays off until explicitly selected.
   On owner loss, channel replacement or `abort()`, call `camera.stop()`
   before the existing teardown. Only this terminal path ends the track.
   Media already handed to WebRTC can still reach the receiver.

Run these hooks on the peer's event loop. The host's nonblocking `latest()`
returns a stable `Sample` from a single latest-frame slot or `None` on loss.
Stamp sequence and `time.monotonic_ns()` at acquisition. An array alone cannot
establish freshness. Use uint8 BGR, even dimensions up to 1280 × 720. The
track pulls at most five times per second and pauses on samples older than
500 ms. Keep media and device credentials out of control messages and logs.
