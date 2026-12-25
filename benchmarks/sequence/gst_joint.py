#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Inspect playbin's negotiated video or audio. No stream linking or forced caps."""
from hashlib import sha256
import json
from pathlib import Path
import sys

from gst_player import Gst, GstVideo, play, inspect


def capture(sample):
    buf = sample.get_buffer()
    pts = sample.get_segment().to_running_time(Gst.Format.TIME, buf.pts)
    caps = sample.get_caps()
    if caps.get_structure(0).get_name() == 'audio/x-raw':
        if sys.argv[2] == 'pcm':
            fields = caps.get_structure(0)
            if fields.get_string('format') != 'S16LE' or fields.get_value('rate') not in (44100, 48000):
                raise ValueError('unexpected PCM caps')
            channels = fields.get_value('channels')
            frames, rest = divmod(buf.get_size(), channels*2)
            if rest:
                raise ValueError('partial audio frame')
            return [sha256(buf.extract_dup(0, buf.get_size())).hexdigest(),
                    pts, buf.duration, channels, frames]
        return ['audio', sha256(buf.extract_dup(0, buf.get_size())).hexdigest(),
                pts, buf.duration, caps.to_string()]
    info = GstVideo.VideoInfo.new_from_caps(caps)
    fmt = info.finfo.name
    if fmt == 'I420':
        return [fmt, *inspect(sample)]
    if fmt != 'RGBA':
        raise RuntimeError('unexpected default video format '+fmt)
    layout = GstVideo.buffer_get_video_meta(buf) or info
    rows = sha256()
    for y in range(info.height):
        rows.update(buf.extract_dup(layout.offset[0]+y*layout.stride[0], info.width*4))
    return [fmt, rows.hexdigest(), pts, buf.duration, info.width, info.height]


if __name__ == '__main__':
    Gst.init(None)
    print(json.dumps(play(Path(sys.argv[1]), audio=sys.argv[2] in ('audio', 'pcm'), capture=capture, both=True)))
