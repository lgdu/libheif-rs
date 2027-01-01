#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Request accurate seeks from a paused playbin. Record actual preroll samples, including gaps."""

from pathlib import Path
import json
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from gst_player import Gst, inspect  # noqa: E402


def event(label, data=None):
    print("trace:" + json.dumps([label, data]), file=sys.stderr, flush=True)


def seek(path, ms, *, trace=False, observer=None):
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
    if observer is not None:
        player.connect("deep-element-added", observer.added)
    if trace:
        def added(_player, _bin, element):
            factory = element.get_factory()
            if factory and factory.get_name() == "libde265dec":
                event("decoder", factory.get_name())
        player.connect("deep-element-added", added)
        event("preroll")
    try:
        player.set_state(Gst.State.PAUSED)
        player.get_state(4 * Gst.SECOND)
        if not sink.try_pull_preroll(4 * Gst.SECOND):
            return "no-preroll"
        if trace:
            event("seek")
        if observer is not None:
            observer.start()
        if not player.seek_simple(
            Gst.Format.TIME, Gst.SeekFlags.FLUSH | Gst.SeekFlags.ACCURATE, ms * Gst.MSECOND
        ):
            return "refused"
        player.get_state(2 * Gst.SECOND)
        sample = sink.try_pull_preroll(2 * Gst.SECOND)
        if not sample:
            if trace:
                event("sample", "no-output")
            return "no-output"
        digest, _, duration, w, h = inspect(sample)
        pts = sample.get_buffer().pts
        presented = sample.get_segment().to_stream_time(Gst.Format.TIME, pts)
        del sample
        result = [digest, presented, duration, w, h, pts]
        if trace:
            event("sample", result)
        return result
    finally:
        if observer is not None:
            observer.end()
        if trace:
            event("drain")
        player.set_state(Gst.State.PLAYING)
        while sink.try_pull_sample(600 * Gst.MSECOND):
            pass
        if trace:
            event("stop")
        player.set_state(Gst.State.NULL)
        if trace:
            event("done")


if __name__ == "__main__":
    Gst.init(None)
    trace = sys.argv[1] == "--trace"
    path, *times = sys.argv[2 if trace else 1:]
    print(json.dumps([seek(Path(path), int(ms), trace=trace) for ms in times]))
