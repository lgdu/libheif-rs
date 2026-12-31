//go:build heif_callbacks

// SPDX-License-Identifier: LGPL-3.0-or-later
// Staged only in the upstream Go test package. Neither the callback nor
// the no-copy read are exposed by its regular Go methods.
package heif

/*
#include <libheif/heif.h>
#include <stdint.h>

extern int p235Cancel(uintptr_t);

static inline int on_cancel(void *opaque) {
    return p235Cancel((uintptr_t)opaque);
}
static inline void set_callback(struct heif_decoding_options *options, uintptr_t id) {
    options->progress_user_data = (void *)id;
    options->num_codec_threads = 1;
    options->cancel_decoding = on_cancel;
}
*/
import "C"

import (
	"runtime"
	"runtime/cgo"
	"sync/atomic"
	"time"
	"unsafe"
)

type cancelGate struct {
	at              int32
	entered, resume chan struct{}
	calls           atomic.Int32
	timeout         atomic.Bool
}

//export p235Cancel
func p235Cancel(id C.uintptr_t) C.int {
	gate := cgo.Handle(id).Value().(*cancelGate)
	if gate.calls.Add(1) != gate.at {
		return 0
	}
	close(gate.entered)
	select {
	case <-gate.resume:
	case <-time.After(30 * time.Second):
		gate.timeout.Store(true)
	}
	return 1
}

func installGate(o *DecodingOptions, gate *cancelGate) cgo.Handle {
	id := cgo.NewHandle(gate)
	C.set_callback(o.options, C.uintptr_t(id))
	return id
}

func readPinned(ctx *Context, data []byte) error {
	e := C.heif_context_read_from_memory_without_copy(ctx.context, unsafe.Pointer(&data[0]), C.size_t(len(data)), nil)
	runtime.KeepAlive(ctx)
	return convertHeifError(e)
}
