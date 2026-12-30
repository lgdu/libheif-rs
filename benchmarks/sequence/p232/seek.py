#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Request accurate seeks from a paused playbin. Record actual preroll samples, including gaps."""

from pathlib import Path
import json
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from gst_player import Gst, inspect  # noqa: E402


def seek(path, ms):
    # Start with a fresh pipeline, so a prior seek or stale decoder can't
    # supply the parameter sets required by this timestamp.
    player = Gst.ElementFactory.make("playbin")
    sink = Gst.ElementFactory.make("appsink")
    sink.set_property("enable-last-sample", False)
    sink.set_property("wait-on-eos", False)
    sink.set_property("sync", False)
    player.set_property("flags", 1)
    player.set_property("video-sink", sink)
    player.set_property("uri", path.resolve().as_uri())
    try:
        player.set_state(Gst.State.PAUSED)
        player.get_state(4 * Gst.SECOND)
        if not sink.try_pull_preroll(4 * Gst.SECOND):
            return "no-preroll"
        if not player.seek_simple(
            Gst.Format.TIME, Gst.SeekFlags.FLUSH | Gst.SeekFlags.ACCURATE, ms * Gst.MSECOND
        ):
            return "refused"
        player.get_state(2 * Gst.SECOND)
        sample = sink.try_pull_preroll(2 * Gst.SECOND)
        if not sample:
            return "no-output"
        digest, _, duration, w, h = inspect(sample)
        pts = sample.get_buffer().pts
        presented = sample.get_segment().to_stream_time(Gst.Format.TIME, pts)
        del sample
        return [digest, presented, duration, w, h, pts]
    finally:
        player.set_state(Gst.State.PLAYING)
        while sink.try_pull_sample(600 * Gst.MSECOND):
            pass
        player.set_state(Gst.State.NULL)


if __name__ == "__main__":
    Gst.init(None)
    print(json.dumps([seek(Path(sys.argv[1]), int(ms)) for ms in sys.argv[2:]]))
