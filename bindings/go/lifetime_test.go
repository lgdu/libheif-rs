// SPDX-License-Identifier: LGPL-3.0-or-later
package heif

import (
	"bytes"
	"crypto/sha256"
	"fmt"
	"os"
	"runtime"
	"sync"
	"testing"
	"time"
)

// Keep upstream's actual finalizers, observing completion rather than
// assuming a particular GC cycle or an ordering between unrelated objects.
func openSet(t *testing.T, released chan<- byte) []*ImageHandle {
	t.Helper()
	ctx, err := NewContext()
	if err != nil {
		t.Fatal(err)
	}
	if err = ctx.ReadFromFile(os.Getenv("HEIF_TEST_RELATIONS")); err != nil {
		t.Fatal(err)
	}
	h, err := ctx.GetPrimaryImageHandle()
	if err != nil {
		t.Fatal(err)
	}
	d, th := h.GetListOfDepthImageIDs(), h.GetListOfThumbnailIDs()
	if len(d) != 1 || len(th) != 1 {
		t.Fatal("missing auxiliary")
	}
	depth, err := h.GetDepthImageHandle(d[0])
	if err != nil {
		t.Fatal(err)
	}
	thumb, err := h.GetThumbnail(th[0])
	if err != nil {
		t.Fatal(err)
	}
	runtime.SetFinalizer(ctx, nil)
	runtime.SetFinalizer(ctx, func(c *Context) { freeHeifContext(c); released <- 'C' })
	for _, item := range []*ImageHandle{h, depth, thumb} {
		runtime.SetFinalizer(item, nil)
		runtime.SetFinalizer(item, func(x *ImageHandle) { freeHeifImageHandle(x); released <- 'H' })
	}
	return []*ImageHandle{h, depth, thumb}
}

func awaitReleases(t *testing.T, released <-chan byte, kind byte, n int) {
	t.Helper()
	deadline := time.Now().Add(15 * time.Second)
	for n > 0 {
		runtime.GC()
		select {
		case got := <-released:
			if got != kind {
				t.Fatalf("released %c while retaining its owner, expected %c", got, kind)
			}
			n--
		case <-time.After(time.Millisecond * 5):
			if time.Now().After(deadline) {
				t.Fatalf("%d %c finalizers still missing", n, kind)
			}
		}
	}
}

func checkSnapshot(p *ImageAccess) ([32]byte, error) {
	w := p.image.GetWidth(ChannelInterleaved) * 4
	h := p.image.GetHeight(ChannelInterleaved)
	fresh, err := p.image.GetPlane(ChannelInterleaved)
	if err != nil {
		return [32]byte{}, err
	}
	if w <= 0 || h <= 0 || w > p.Stride || w > fresh.Stride || len(p.Plane) < p.Stride*h || len(fresh.Plane) < fresh.Stride*h {
		return [32]byte{}, fmt.Errorf("invalid plane geometry")
	}
	data := make([]byte, 0, w*h)
	for y := 0; y < h; y++ {
		a := p.Plane[y*p.Stride:][:w]
		b := fresh.Plane[y*fresh.Stride:][:w]
		if !bytes.Equal(a, b) {
			return [32]byte{}, fmt.Errorf("row %d changed", y)
		}
		data = append(data, b...)
	}
	// C.GoBytes snapshots are writable copies. Mutating one cannot change
	// the live native plane or another access retained by the caller.
	fresh.Plane[0] ^= 0xff
	again, err := p.image.GetPlane(ChannelInterleaved)
	if err != nil {
		return [32]byte{}, err
	}
	if p.Plane[0] != data[0] || again.Plane[0] != data[0] {
		return [32]byte{}, fmt.Errorf("aliased plane")
	}
	runtime.KeepAlive(p)
	return sha256.Sum256(data), nil
}

func TestConcurrentReleases(t *testing.T) {
	const sets = 4
	released := make(chan byte, 7*sets)
	var handles []*ImageHandle
	for i := 0; i < sets; i++ {
		handles = append(handles, openSet(t, released)...)
	}
	awaitReleases(t, released, 'C', sets)
	planes := make([]*ImageAccess, len(handles))
	var workers sync.WaitGroup
	for i, h := range handles {
		workers.Add(1)
		go func(i int, h *ImageHandle) {
			defer workers.Done()
			img, err := h.DecodeImage(ColorspaceRGB, ChromaInterleavedRGBA, nil)
			if err != nil {
				t.Error(err)
				return
			}
			runtime.SetFinalizer(img, nil)
			runtime.SetFinalizer(img, func(x *Image) { freeHeifImage(x); released <- 'I' })
			planes[i], err = img.GetPlane(ChannelInterleaved)
			if err != nil {
				t.Error(err)
			}
		}(i, h)
	}
	handles = nil
	runtime.GC()
	workers.Wait()
	if t.Failed() {
		return
	}
	awaitReleases(t, released, 'H', 3*sets)
	sums := make([][32]byte, len(planes))
	for i, p := range planes {
		workers.Add(1)
		go func(i int, p *ImageAccess) {
			defer workers.Done()
			sum, err := checkSnapshot(p)
			if err != nil {
				t.Error(err)
				return
			}
			sums[i] = sum
		}(i, p)
	}
	planes = nil
	runtime.GC()
	workers.Wait()
	awaitReleases(t, released, 'I', 3*sets)
	for i, v := range sums {
		if v != sums[i%3] {
			t.Fatalf("non-deterministic pixels at %d", i)
		}
	}
	fmt.Printf("lifetime,%d,%d,%d,%x,%x,%x\n", sets, 3*sets, 3*sets, sums[0], sums[1], sums[2])
}
