#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Record video actually delivered by playbin, with no seek, replay or forced demuxer."""
import hashlib
import json
from pathlib import Path
import sys
import time

import gi

for module in ('Gst', 'GstVideo', 'GstApp'):
    gi.require_version(module, '1.0')
from gi.repository import Gst, GstVideo, GstApp  # noqa: E402


def inspect(sample):
    buf = sample.get_buffer()
    seg = sample.get_segment()
    pts = seg.to_running_time(Gst.Format.TIME, buf.pts)
    info = GstVideo.VideoInfo.new_from_caps(sample.get_caps())
    layout = GstVideo.buffer_get_video_meta(buf) or info
    w, h = info.width, info.height
    if info.finfo.name != 'I420':
        raise ValueError(f'unexpected sink layout {info.finfo.name}')
    digest = hashlib.sha256()
    ok, mapped = buf.map(Gst.MapFlags.READ)
    if not ok:
        raise ValueError('video buffer unavailable')
    try:
        pixels = mapped.data
        for i, div in enumerate((1, 2, 2)):
            stride, offset = layout.stride[i], layout.offset[i]
            width, height = (w+div-1)//div, (h+div-1)//div
            for y in range(height):
                start = offset + y*stride
                if start < 0 or start+width > mapped.size:
                    raise ValueError('short plane')
                digest.update(pixels[start:start+width])
    finally:
        buf.unmap(mapped)
    return [digest.hexdigest(), pts, buf.duration, w, h]


def play(path, *, audio=False, capture=inspect, both=False):
    for name in ('playbin', 'qtdemux', 'av1dec', 'libde265dec', 'appsink'):
        if not Gst.ElementFactory.find(name):
            raise RuntimeError('missing GStreamer element '+name)
    player = Gst.ElementFactory.make('playbin')
    sink = Gst.ElementFactory.make('appsink')
    sink.set_property('sync', True)
    sink.set_property('max-buffers', 4)
    sink.set_property('enable-last-sample', False)
    player.set_property('flags', 3 if both else (2 if audio else 1))
    if both:
        discard = Gst.ElementFactory.make('fakesink')
        discard.set_property('sync', False)
        player.set_property('video-sink' if audio else 'audio-sink', discard)
    player.set_property('audio-sink' if audio else 'video-sink', sink)
    player.set_property('uri', path.resolve().as_uri())
    bus = player.get_bus()
    frames = []
    deadline = time.monotonic() + 8
    try:
        player.set_state(Gst.State.PLAYING)
        while time.monotonic() < deadline:
            sample = sink.try_pull_sample(50*Gst.MSECOND)
            if sample:
                frames.append(capture(sample))
                if len(frames) >= 256:
                    return 'limit', frames
                continue
            msg = bus.timed_pop_filtered(5*Gst.MSECOND, Gst.MessageType.EOS | Gst.MessageType.ERROR)
            if msg:
                if msg.type == Gst.MessageType.ERROR:
                    err, debug = msg.parse_error()
                    if 'no known streams found' in (debug or ''):
                        return 'no-stream', frames
                    raise RuntimeError(f'{err} {debug}')
                return 'eos', frames
        return 'timeout', frames
    finally:
        player.set_state(Gst.State.NULL)


if __name__ == '__main__':
    Gst.init(None)
    print(json.dumps(play(Path(sys.argv[1]))))
