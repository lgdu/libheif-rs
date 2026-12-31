//go:build heif_callbacks

// SPDX-License-Identifier: LGPL-3.0-or-later
package heif

import (
	"crypto/sha256"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"testing"
	"time"
)

// One allocation contains two non-overlapping files. For no-copy input,
// retain the pin until both native contexts and both handles are released.
// The normal upstream ReadFromMemory route must survive an early overwrite.
type slab struct {
	data []byte
	pin  runtime.Pinner
}

type observed struct {
	ctx, handle, option, image, buffer chan byte
}

func events() observed {
	return observed{make(chan byte, 2), make(chan byte, 2), make(chan byte, 1), make(chan byte, 2), make(chan byte, 1)}
}

func wrap(s *slab, data []byte, pinned bool, r observed) (*ImageHandle, error) {
	ctx, e := NewContext()
	if e != nil {
		return nil, e
	}
	var lease *slab
	if pinned {
		lease = s
		e = readPinned(ctx, data)
	} else {
		e = ctx.ReadFromMemory(data)
	}
	if e != nil {
		return nil, e
	}
	h, e := ctx.GetPrimaryImageHandle()
	if e != nil {
		return nil, e
	}
	runtime.SetFinalizer(ctx, nil)
	runtime.SetFinalizer(ctx, func(v *Context) {
		freeHeifContext(v)
		runtime.KeepAlive(lease)
		r.ctx <- 'C'
	})
	runtime.SetFinalizer(h, nil)
	runtime.SetFinalizer(h, func(v *ImageHandle) {
		freeHeifImageHandle(v)
		runtime.KeepAlive(lease)
		r.handle <- 'H'
	})
	return h, nil
}

func openShared(t *testing.T, pinned bool, r observed) [2]*ImageHandle {
	t.Helper()
	read := func(codec string) []byte {
		data, err := os.ReadFile(filepath.Join(os.Getenv("HEIF_PROGRESS_INPUT"), "progress."+codec))
		if err != nil || len(data) < 128 {
			t.Fatalf("input %s: %v", codec, err)
		}
		return data
	}
	a, b := read("heic"), read("avif")
	s := &slab{data: append(a[:len(a):len(a)], b...)}
	if pinned {
		s.pin.Pin(&s.data[0])
	}
	runtime.SetFinalizer(s, func(x *slab) {
		x.pin.Unpin()
		r.buffer <- 'B'
	})
	var out [2]*ImageHandle
	for i, part := range [][]byte{s.data[:len(a)], s.data[len(a):]} {
		h, err := wrap(s, part, pinned, r)
		if err != nil {
			t.Fatal(err)
		}
		out[i] = h
	}
	if !pinned {
		clear(s.data)
	}
	return out
}

func checksum(h *ImageHandle, r observed) (string, error) {
	img, e := h.DecodeImage(ColorspaceMonochrome, ChromaMonochrome, nil)
	if e != nil {
		return "", e
	}
	runtime.SetFinalizer(img, nil)
	runtime.SetFinalizer(img, func(x *Image) { freeHeifImage(x); r.image <- 'I' })
	sum := sha256.New()
	for _, c := range []Channel{ChannelY, ChannelAlpha} {
		p, err := img.GetPlane(c)
		if err != nil {
			return "", err
		}
		if img.GetWidth(c) != 126 || img.GetHeight(c) != 116 || p.Stride < 126 {
			return "", fmt.Errorf("wrong plane %v", c)
		}
		for y := 0; y < 116; y++ {
			sum.Write(p.Plane[y*p.Stride : y*p.Stride+126])
		}
	}
	runtime.KeepAlive(img)
	return fmt.Sprintf("%x", sum.Sum(nil)), nil
}

func canceled(h *ImageHandle, g *cancelGate, r observed) (string, error) {
	opt, e := NewDecodingOptions()
	if e != nil {
		return "", e
	}
	runtime.SetFinalizer(opt, nil)
	runtime.SetFinalizer(opt, func(v *DecodingOptions) { freeHeifDecodingOptions(v); r.option <- 'O' })
	id := installGate(opt, g)
	image, e := h.DecodeImage(ColorspaceMonochrome, ChromaMonochrome, opt)
	runtime.KeepAlive(opt)
	id.Delete()
	err, ok := e.(*HeifError)
	if !ok || err.Code != ErrorCanceled || err.Subcode != 0 || image != nil {
		return "", fmt.Errorf("cancel returned image=%t error=%v", image != nil, e)
	}
	return checksum(h, r)
}

func mixedCancel(t *testing.T, pinned bool, which int, at int32) {
	t.Helper()
	r := events()
	handles := openShared(t, pinned, r)
	gate := &cancelGate{at: at, entered: make(chan struct{}), resume: make(chan struct{})}
	done := make(chan string, 1)
	go func(h *ImageHandle) {
		sum, err := canceled(h, gate, r)
		if err != nil {
			t.Error(err)
		}
		done <- sum
	}(handles[which])
	handles[which] = nil
	select {
	case <-gate.entered:
	case <-time.After(15 * time.Second):
		close(gate.resume)
		<-done
		t.Fatal("missing cancellation poll")
	}
	resumed := false
	defer func() {
		if !resumed {
			close(gate.resume)
			<-done
		}
	}()
	awaitReleases(t, r.ctx, 'C', 2)
	if !pinned {
		awaitReleases(t, r.buffer, 'B', 1)
	}
	sibling, e := checksum(handles[1-which], r)
	if e != nil {
		t.Fatal(e)
	}
	handles[1-which] = nil
	awaitReleases(t, r.handle, 'H', 1)
	awaitReleases(t, r.image, 'I', 1)
	runtime.GC()
	if len(r.buffer)+len(r.handle)+len(r.option) != 0 {
		t.Fatal("finalized a live input or option")
	}
	close(gate.resume)
	resumed = true
	retry := <-done
	if gate.timeout.Load() || gate.calls.Load() != at || len(retry) != 64 {
		t.Fatal("stalled or extra callback")
	}
	awaitReleases(t, r.handle, 'H', 1)
	awaitReleases(t, r.image, 'I', 1)
	awaitReleases(t, r.option, 'O', 1)
	if pinned {
		awaitReleases(t, r.buffer, 'B', 1)
	}
	fmt.Printf("shared,%t,%d,%d,%s,%s\n", pinned, which, at, sibling, retry)
}

func TestMixedCancel(t *testing.T) {
	for _, pinned := range []bool{false, true} {
		for i := 0; i < 2; i++ {
			for _, at := range []int32{1, 4, 5, 8} {
				mixedCancel(t, pinned, i, at)
			}
		}
	}
}
