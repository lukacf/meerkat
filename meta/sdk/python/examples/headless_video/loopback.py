"""Run with python -m unittest -v loopback. Both peers use synthetic media."""

import asyncio
import unittest
from dataclasses import replace
from time import monotonic_ns

import numpy as np
from aiortc import AudioStreamTrack, RTCConfiguration, RTCPeerConnection
from aiortc.sdp import SessionDescription
from meerkat_meta import ActiveLiveChannelHandle

from camera import CameraLease, CameraTrack, Sample


class Bars:
    def __init__(self, reverse=False):
        self.reads = []
        self.pixels = np.zeros((48, 96, 3), np.uint8)
        for i in range(3):
            self.pixels[:, i * 32 : (i + 1) * 32, 2 - i if reverse else i] = 240

    def __call__(self):
        self.reads.append(monotonic_ns())
        return Sample(len(self.reads), self.reads[-1], self.pixels)


class Loopback(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.left = RTCPeerConnection(RTCConfiguration(iceServers=[]))
        self.right = right = RTCPeerConnection(RTCConfiguration(iceServers=[]))
        self.addAsyncCleanup(right.close)
        self.addAsyncCleanup(self.left.close)
        self.remote = {}

        @right.on("track")
        def on_track(track):
            self.remote[track.kind] = track

        self.bars = Bars()
        self.lease = self.current = CameraLease("operator", "call", 7, self.bars)
        self.left.addTrack(AudioStreamTrack())
        self.camera = CameraTrack(self.left, "call", lambda: self.current)
        self.active = ActiveLiveChannelHandle(
            "call", "target", "client_context", "test"
        )
        await self.left.setLocalDescription(await self.left.createOffer())
        await right.setRemoteDescription(self.left.localDescription)
        await right.setLocalDescription(await right.createAnswer())
        await self.left.setRemoteDescription(right.localDescription)
        media = SessionDescription.parse(right.localDescription.sdp).media
        (video,) = [m for m in media if m.kind == "video"]
        self.assertEqual(video.direction, "recvonly")
        self.assertEqual({c.mimeType for c in video.rtp.codecs}, {"video/H264"})
        await asyncio.wait_for(self.remote["audio"].recv(), 5)

    async def counts(self):
        stats = await self.left.getStats()
        outgoing = {s.kind: s for s in stats.values() if s.type == "outbound-rtp"}
        received = await self.right.getStats()
        (audio,) = [
            s
            for s in received.values()
            if s.type == "inbound-rtp" and s.kind == "audio"
        ]
        return outgoing["video"].framesSent, audio.packetsReceived

    async def assert_audio_only(self):
        video, audio = await self.counts()
        await asyncio.sleep(0.45)  # two full capture intervals
        later_video, later_audio = await self.counts()
        self.assertEqual(video, later_video)
        self.assertGreater(later_audio, audio)

    async def test_switch_and_stop(self):
        with self.assertRaises(PermissionError):
            self.camera.select(self.lease)
        await self.assert_audio_only()
        self.assertFalse(self.bars.reads)
        self.camera.activate(self.active)
        for wrong in ({"caller": "other"}, {"generation": 6}, {"channel_id": "old"}):
            with self.assertRaises(PermissionError):
                self.camera.select(replace(self.lease, **wrong))

        self.camera.select(self.lease)
        video = self.remote["video"]
        first = await asyncio.wait_for(video.recv(), 5)
        expected = np.eye(3, dtype=int) * 240
        np.testing.assert_allclose(
            first.to_ndarray(format="bgr24")[24, 16::32], expected, atol=10
        )

        replacement = Bars(reverse=True)
        self.current = replace(self.lease, latest=replacement)
        old_reads = len(self.bars.reads)
        self.camera.select(self.current)
        # Drain pictures already in the receiver jitter buffer before the switch.
        for _ in range(old_reads):
            await asyncio.wait_for(video.recv(), 5)
        last = await asyncio.wait_for(video.recv(), 5)
        np.testing.assert_allclose(
            last.to_ndarray(format="bgr24")[24, 16::32], expected[::-1], atol=10
        )
        self.assertGreater(last.pts, first.pts)
        self.assertEqual(len(self.bars.reads), old_reads)
        self.assertGreaterEqual(replacement.reads[0] - self.bars.reads[-1], 190_000_000)
        self.current = None
        reads = len(replacement.reads)
        await self.assert_audio_only()
        self.assertEqual(len(replacement.reads), reads)
        self.assertFalse(self.camera.sharing)
        self.current = replace(self.lease, latest=replacement)
        await self.assert_audio_only()
        self.camera.select(self.current)
        await asyncio.wait_for(video.recv(), 5)
        self.assertGreater(len(replacement.reads), reads)
        self.camera.pause()
        await self.assert_audio_only()
        self.camera.stop()
        await self.assert_audio_only()
        with self.assertRaises(PermissionError):
            self.camera.select(self.current)

    async def test_cached_picture_never_replays(self):
        self.camera.activate(self.active)
        frozen = None

        def latest():
            nonlocal frozen
            if frozen is None:
                frozen = self.bars()
            return frozen

        self.current = replace(self.lease, latest=latest)
        self.camera.select(self.current)
        await asyncio.sleep(0.85)
        self.assertFalse(self.camera.sharing)
        self.assertEqual((await self.counts())[0], 1)

    async def test_loss_and_stale_frames(self):
        self.camera.activate(self.active)
        lease = self.lease
        self.camera.select(lease)
        self.current = None
        await self.assert_audio_only()
        self.current = lease
        await self.assert_audio_only()
        self.assertFalse(self.bars.reads)

        def lose_during_capture():
            self.current = None
            return self.bars()

        def broken():
            raise OSError("source gone")

        for latest in (
            lose_during_capture,
            broken,
            lambda: None,
            lambda: Sample(1, monotonic_ns() - 600_000_000, self.bars.pixels),
            lambda: Sample(1, monotonic_ns(), np.empty((2, 1282, 3), np.uint8)),
        ):
            self.current = replace(lease, latest=latest)
            self.camera.select(self.current)
            await self.assert_audio_only()
            self.assertFalse(self.camera.sharing)
        self.assertEqual((await self.counts())[0], 0)
