#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Explicit application pipeline. Consume player-read output, not playbin."""
from hashlib import sha256
import json
import sys

import gi

for module in ('Gst', 'GstVideo', 'GstApp'):
    gi.require_version(module, '1.0')
from gi.repository import Gst, GstVideo, GstApp  # noqa: E402


def attach(pipeline, name, fmt, width, height):
    src = pipeline.get_by_name(name)
    # FFprobe verifies the source and auxiliary ranges before playback.
    # GStreamer defaults GRAY8 to full and I420 to limited without caps.
    color = {'pc': '1:4:7:1', 'tv': '2:3:7:1'}[sys.argv[1]]
    src.set_property('caps', Gst.Caps.from_string(
        f'video/x-raw,format={fmt},width={width},height={height},framerate=0/1,colorimetry={color}'))
    return src


def combine(stream):
    w, h, hz, plays, _, _, _ = stream.readline().split()
    w, h, hz = int(w), int(h), int(hz)
    # The two public clips have packed I420 / GRAY8 strides without padding.
    if w % 8 or h % 2 or plays != b'1':
        raise ValueError('expected aligned, single-pass animation')
    pipeline = Gst.parse_launch(
        'appsrc name=color format=time ! queue ! merge.sink '
        'appsrc name=mask format=time ! queue ! merge.alpha '
        'alphacombine name=merge ! video/x-raw,format=A420 ! appsink name=sink sync=false')
    color = attach(pipeline, 'color', 'I420', w, h)
    mask = attach(pipeline, 'mask', 'GRAY8', w, h)
    sink = pipeline.get_by_name('sink')
    frames = []
    try:
        pipeline.set_state(Gst.State.PLAYING)
        while line := stream.readline():
            _, _, pts, duration, alpha = map(int, line.split())
            if alpha != 1:
                raise ValueError('missing coverage')
            for src, size in [(color, w*h*3//2), (mask, w*h)]:
                data = stream.read(size)
                if len(data) != size:
                    raise ValueError('short picture')
                buf = Gst.Buffer.new_wrapped(data)
                buf.pts = pts*Gst.SECOND//hz
                buf.duration = duration*Gst.SECOND//hz
                if src.emit('push-buffer', buf) != Gst.FlowReturn.OK:
                    raise RuntimeError('appsrc did not accept frame')
            sample = sink.try_pull_sample(5*Gst.SECOND)
            if not sample:
                raise RuntimeError('no A420 output')
            buf = sample.get_buffer()
            info = GstVideo.VideoInfo.new_from_caps(sample.get_caps())
            if (info.finfo.name, info.width, info.height) != ('A420', w, h):
                raise ValueError('unexpected composite')
            layout = GstVideo.buffer_get_video_meta(buf) or info
            pixels = buf.extract_dup(0, buf.get_size())
            planes = [sha256(), sha256()]
            for i, div in enumerate([1, 2, 2, 1]):
                for y in range(h//div):
                    start = layout.offset[i]+y*layout.stride[i]
                    plane = pixels[start:start+w//div]
                    if len(plane) != w//div:
                        raise ValueError('short composite')
                    planes[int(i == 3)].update(plane)
            frames.append([planes[0].hexdigest(), planes[1].hexdigest(), buf.pts, buf.duration])
        for src in [color, mask]:
            src.emit('end-of-stream')
        if sink.try_pull_sample(5*Gst.SECOND) or not sink.is_eos():
            raise RuntimeError('unexpected end of composite stream')
    finally:
        pipeline.set_state(Gst.State.NULL)
    return frames


if __name__ == '__main__':
    Gst.init(None)
    print(json.dumps(combine(sys.stdin.buffer)))
