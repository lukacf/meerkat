"""A host-owned, pull-only camera on an existing GPT Live 1.2 WebRTC peer."""

from __future__ import annotations

import asyncio
from collections.abc import Callable
from dataclasses import dataclass, field
from time import monotonic_ns

import numpy as np
from aiortc import RTCPeerConnection, RTCRtpSender, VideoStreamTrack
from aiortc.mediastreams import VIDEO_CLOCK_RATE, VIDEO_TIME_BASE, MediaStreamError
from av import VideoFrame
from meerkat_meta import ActiveLiveChannelHandle
from numpy.typing import NDArray


@dataclass(frozen=True)
class Sample:
    sequence: int
    captured_ns: int  # monotonic_ns() at acquisition, never at lookup
    bgr: NDArray[np.uint8] = field(repr=False)


@dataclass(frozen=True, eq=False)
class CameraLease:
    """Issued and held by the host for one caller, call, generation and source."""

    caller: str
    channel_id: str
    generation: int
    latest: Callable[[], Sample | None] = field(repr=False)


class CameraTrack(VideoStreamTrack):
    """Run all methods on the peer's event loop. Only stop() ends the track."""

    def __init__(
        self,
        peer: RTCPeerConnection,
        channel_id: str,
        current: Callable[[], CameraLease | None],
    ) -> None:
        super().__init__()
        self._channel = channel_id
        self._current = current
        self._peer = peer
        self._active = False
        self._selected: CameraLease | None = None
        self._wake = asyncio.Event()
        self._origin = self._next = monotonic_ns()
        codecs = RTCRtpSender.getCapabilities("video").codecs
        h264 = [c for c in codecs if c.mimeType.lower() == "video/h264"]
        if not h264 or any(t.kind == "video" for t in peer.getTransceivers()):
            raise ValueError("need an unused video slot and H.264")
        self._video = peer.addTransceiver(self, direction="sendonly")
        self._video.setCodecPreferences(h264)

        @peer.on("connectionstatechange")
        def on_connection() -> None:
            if peer.connectionState in ("failed", "closed", "disconnected"):
                self.stop()
            elif peer.connectionState != "connected":
                self.pause()

    def activate(self, active: ActiveLiveChannelHandle) -> None:
        if active.channel_id != self._channel or self.readyState != "live":
            raise ValueError("camera belongs to a different or ended channel")
        self._active = True

    @property
    def available(self) -> bool:
        return (
            self._active
            and self.readyState == "live"
            and self._peer.connectionState == "connected"
            and self._video.currentDirection == "sendonly"
            and self._video.sender.track is self
        )

    @property
    def sharing(self) -> bool:
        return self._selected is not None

    def select(self, lease: CameraLease) -> None:
        # The host returns the actual grant object. A copy with equal fields
        # (including one reconstructed from a control request) cannot start it.
        if (
            not self.available
            or lease.channel_id != self._channel
            or self._current() is not lease
        ):
            raise PermissionError("camera unavailable or lease no longer current")
        self._selected = lease
        self._sequence = -1
        self._after = monotonic_ns()
        self._wake.set()

    def pause(self) -> None:
        self._selected = None
        self._wake.clear()

    def stop(self) -> None:
        self.pause()
        super().stop()
        self._wake.set()

    async def recv(self) -> VideoFrame:
        # A recv exception can end the RTP sender. Park it across pauses and
        # source changes. Re-read the selection after every await.
        while self.readyState == "live":
            if not self.sharing:
                await self._wake.wait()
                continue
            remaining = self._next - monotonic_ns()
            if remaining > 0:
                await asyncio.sleep(remaining / 1e9)
                continue
            self._next = monotonic_ns() + 200_000_000  # at most 5 pulls/s
            try:
                frame = self._pull()
                if frame is not None:
                    return frame
            except Exception:  # noqa: BLE001 - protect the sender from host callbacks
                # Fail closed without logging a device error containing media.
                self.pause()
        raise MediaStreamError

    def _pull(self) -> VideoFrame | None:
        lease = self._selected
        if lease is None or not self.available or self._current() is not lease:
            self.pause()
            return None
        sample = lease.latest()
        now = monotonic_ns()
        if sample is None or not 0 <= now - sample.captured_ns <= 500_000_000:
            self.pause()
            return None
        if sample.sequence <= self._sequence or sample.captured_ns <= self._after:
            return None  # duplicate or cached before this selection
        pixels = sample.bgr
        height, width, channels = pixels.shape
        if (
            pixels.dtype != np.uint8
            or channels != 3
            or width % 2
            or height % 2
            or not 2 <= width <= 1280
            or not 2 <= height <= 720
        ):
            self.pause()
            return None
        frame = VideoFrame.from_ndarray(pixels, format="bgr24")
        if self._selected is not lease or self._current() is not lease:
            self.pause()
            return None
        self._sequence, self._after = sample.sequence, sample.captured_ns
        frame.pts = (now - self._origin) * VIDEO_CLOCK_RATE // 1_000_000_000
        frame.time_base = VIDEO_TIME_BASE
        return frame
