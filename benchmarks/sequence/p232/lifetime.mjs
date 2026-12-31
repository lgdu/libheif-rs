// SPDX-License-Identifier: LGPL-3.0-or-later
// Two independently paced movies in one dedicated worker. Only observe
// allocations made by this worker. Never replace the module or its exports.
const require = (condition, message) => { if (!condition) throw new Error(message); };
function latch() {
  let open;
  const wait = new Promise(resolve => { open = resolve; });
  return { wait, open };
}

const parts = 9;
const page = 65536;
async function pair(decode, renderer, movies, victim, stage, observe, held) {
  // Real imported Wasm memories, deliberately grown by appending valid,
  // unreferenced padding. The two files differ in descriptions and duration.
  const data = movies.map((movie, i) => {
    const extra = (48 + i * 32) * page;
    const input = new Uint8Array(movie.length + extra);
    input.set(movie);
    new DataView(input.buffer).setUint32(movie.length, extra);
    input.set([102, 114, 101, 101], movie.length + 4); // free
    return input;
  });

  const ready = latch(), abort = new AbortController();
  const pending = latch();
  // The producer or UI may retain an unresolved promise after cancellation.
  // Hold it across collection without retaining our other local state.
  held.push(pending);
  const listeners = new Set();
  const signal = abort.signal;
  for (const [name, op] of [["addEventListener", "add"], ["removeEventListener", "delete"]]) {
    const original = signal[name].bind(signal);
    signal[name] = (event, fn, opts) => {
      if (event === "abort") listeners[op](fn);
      original(event, fn, opts);
    };
  }

  const streams = data.map(() => ({
    chunks: 0, frames: 0, returned: 0, detached: 0, peak: 0,
    sent: Array.from({length:parts}, latch), drawn: [latch(), latch()],
  }));
  async function play(i) {
    const me = streams[i], peer = streams[1-i], bytes = data[i];
    const draw = renderer();
    const stalled = i === victim && stage === "input";
    let last;
    const source = {
      [Symbol.asyncIterator]() { return this; },
      async next() {
        if (last) {
          // A chunk is no longer owned by the reader upon the next pull.
          last.fill(0);
          last = undefined;
        }
        const k = me.chunks;
        if (k === parts) return {done:true};
        if (stalled && k === 5) {
          ready.open();
          return pending.wait;
        }
        if (k && (stage === "display" || k <= 5)) await peer.sent[k-1].wait;
        last = bytes.slice(Math.floor(k * bytes.length / parts), Math.floor((k+1) * bytes.length / parts));
        me.sent[k].open();
        me.chunks++;
        return {value:last, done:false};
      },
      return() { me.returned++; return {done:true}; },
    };
    try {
      const count = await decode.decodeFragments(source, {
        reuseOutput:true, signal: i === victim ? signal : undefined,
        async onFrame(frame, j) {
          require(j === me.frames && frame.timestamp === j * 40000 && frame.duration === 40000,
            "worker timing");
          require(frame.memoryBytes > 64 * page, "decoder memory did not grow");
          me.peak = Math.max(me.peak, frame.memoryBytes);
          observe.outputs.push(new WeakRef(frame.data));
          await draw(frame,j);
          me.frames++;
          if (j % 2 === 0) {
            const buffer = frame.data.buffer;
            structuredClone(buffer, {transfer:[buffer]});
            require(!frame.data.byteLength, "failed to transfer frame");
            me.detached++;
          }
          if (stage === "display" && j < 2) {
            me.drawn[j].open();
            await peer.drawn[j].wait;
            if (j === 1 && i === victim) {
              ready.open();
              return pending.wait;
            }
          }
          if (i !== victim && j === 1) {
            await ready.wait;
            abort.abort(new Error("stop one movie"));
          }
        },
      });
      require(i !== victim && count === [4,12][i] && me.frames === count && me.chunks === parts,
        "lost or additional worker frames");
    } catch (e) {
      if (i !== victim || !signal.aborted || e !== signal.reason) throw e;
      require(me.frames === (stalled ? 0 : 2) && me.chunks === (stalled ? 5 : parts),
        "late callback after cancellation");
    }
    require(me.returned === Number(stalled), "iterator not returned exactly once");
  }
  await Promise.all([play(0), play(1)]);
  require(listeners.size === 0, "dangling abort listener");
  return [stage, victim, ...streams.flatMap(s => [s.chunks,s.frames,s.returned,s.detached,s.peak]), listeners.size];
}

export async function lifetime(decode, renderer) {
  const movies = await Promise.all(["pair-hvc1-flat.mp4","switches-hev1-sync.mp4"].map(
    async name => new Uint8Array(await (await fetch(name)).arrayBuffer())));
  const results = [];
  for (const stage of ["input","display"]) for (const victim of [0,1]) {
    const held = [], observe = { memories:[], outputs:[] };
    const original = WebAssembly.Memory;
    let row;
    try {
      WebAssembly.Memory = new Proxy(original, {
        construct(Class,args) {
          const memory = new Class(...args);
          observe.memories.push(new WeakRef(memory));
          return memory;
        },
      });
      row = await pair(decode, renderer, movies, victim, stage, observe, held);
    } finally { WebAssembly.Memory = original; }
    require(observe.memories.length === 2, "expected separate decoder memories");
    // WeakRef liveness is sampled after a turn boundary. Only require prompt
    // collection on a test engine with an explicit GC hook.
    const forced = typeof self.gc === "function";
    for (let k = 0; k < 3; k++) {
      await new Promise(resolve => setTimeout(resolve,0));
      if (forced) self.gc();
    }
    const counts = [];
    for (const refs of Object.values(observe)) {
      const freed = refs.filter(ref => !ref.deref()).length;
      counts.push(refs.length, freed);
      require(!forced || freed === refs.length, "retained " + (refs.length - freed) + "/" + refs.length);
    }
    results.push([...row, Number(forced), ...counts]);
    for (const item of held) item.open({done:true});
  }
  return results;
}
