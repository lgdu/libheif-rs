#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Read-only pad snapshots before/after a single playbin seek. A fresh process per trial."""
import json
from hashlib import sha256
from pathlib import Path
import re
import sys

from seek import Gst, seek


def types(data, stream, size):
    if stream == "byte-stream":
        units = re.split(b"\x00\x00+\x01", data)
    elif stream in ("hvc1", "hev1"):
        units = []
        while data:
            n = int.from_bytes(data[:size], "big")
            if n == 0 or n + size > len(data):
                return "incomplete"
            units.append(data[size:size+n])
            data = data[size+n:]
    else:
        return ""
    return ".".join(str((u[0] >> 1) & 63) for u in units if u)


def ms(value):
    return value // Gst.MSECOND if value != Gst.CLOCK_TIME_NONE else -1


def log(row):
    print(json.dumps(row, separators=(",", ":")), flush=True)


class Observer:
    active = True

    def added(self, player, parent, element):
        factory = element.get_factory()
        if not factory:
            return
        name = factory.get_name()
        if name == "qtdemux":
            element.connect("pad-added", lambda e, pad: self.watch(pad, "demux"))
        elif name in ("h265parse", "libde265dec"):
            short = "parser" if name == "h265parse" else "decoder"
            for pad in ("sink", "src"):
                self.watch(element.get_static_pad(pad), short + "-" + pad)

    def start(self):
        log(["seek"])

    def end(self):
        self.active = False
        log(["drain"])

    def watch(self, pad, tag):
        if pad is None:
            return
        current = ["", 0, 0, "", 4]

        def inspect(pad, info):
            if not self.active:
                return Gst.PadProbeReturn.OK
            typ = Gst.PadProbeType
            if info.type & typ.BUFFER:
                b = info.get_buffer()
                data = b.extract_dup(0, b.get_size())
                nals = types(data, current[0], current[4])
                log([tag, "buffer", *current[:4], ms(b.pts), ms(b.duration), nals, len(data),
                     sha256(data).hexdigest()[:16]])
            elif info.type & (typ.EVENT_FLUSH | typ.EVENT_DOWNSTREAM):
                event = info.get_event()
                if event.type == Gst.EventType.CAPS:
                    caps = event.parse_caps().get_structure(0)
                    h = caps.get_value("codec_data")
                    data = h.extract_dup(0, h.get_size()) if h else b""
                    current[:] = [caps.get_value("stream-format") or "", caps.get_value("width") or 0,
                                  caps.get_value("height") or 0, sha256(data).hexdigest()[:12] if data else "",
                                  (data[21] & 3) + 1 if len(data) > 21 else 4]
                    log([tag, "caps", *current[:4]])
                elif event.type == Gst.EventType.SEGMENT:
                    seg = event.parse_segment()
                    log([tag, "segment", ms(seg.start), ms(seg.stop), ms(seg.time)])
                elif event.type in (Gst.EventType.FLUSH_START, Gst.EventType.FLUSH_STOP, Gst.EventType.EOS):
                    log([tag, event.type.value_nick])
            return Gst.PadProbeReturn.OK

        typ = Gst.PadProbeType
        pad.add_probe(typ.BUFFER | typ.EVENT_DOWNSTREAM | typ.EVENT_FLUSH, inspect)


def replay(path, ms):
    """Replace only the source and demuxer with an independently selected sample pair."""
    from switch_config import mapping
    from seek import inspect

    frames = mapping(path)
    start = (ms // 80) * 2
    _, (codec, w, h, config), _ = frames[start]
    pipeline = Gst.parse_launch(
        "appsrc name=src format=time ! h265parse ! libde265dec ! "
        "appsink name=dst sync=false wait-on-eos=false enable-last-sample=false")
    source = pipeline.get_by_name("src")
    sink = pipeline.get_by_name("dst")
    caps = Gst.Caps.from_string(
        f"video/x-h265,stream-format={codec},alignment=au,width={w},height={h},framerate=25/1")
    caps.set_value("codec_data", Gst.Buffer.new_wrapped(config))
    source.set_property("caps", caps)
    results = []
    try:
        pipeline.set_state(Gst.State.PLAYING)
        for i in (start, start+1):
            buf = Gst.Buffer.new_wrapped(frames[i][2])
            buf.pts = buf.dts = i * 40 * Gst.MSECOND
            buf.duration = 40 * Gst.MSECOND
            if i != start:
                buf.set_flags(Gst.BufferFlags.DELTA_UNIT)
            assert source.emit("push-buffer", buf) == Gst.FlowReturn.OK
        source.emit("end-of-stream")
        while sample := sink.try_pull_sample(2 * Gst.SECOND):
            values = inspect(sample)
            results.append(values + [sample.get_buffer().pts])
        log(["pair", results])
    finally:
        pipeline.set_state(Gst.State.NULL)


if __name__ == "__main__":
    Gst.init(None)
    if sys.argv[1] == "pair":
        replay(Path(sys.argv[2]), int(sys.argv[3]))
    else:
        log(["result", seek(Path(sys.argv[1]), int(sys.argv[2]), observer=Observer(), trace=True)])
