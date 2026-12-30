// SPDX-License-Identifier: LGPL-3.0-or-later
package heif

import (
	"image"
	"image/color"
	"os"
	"path/filepath"
	"runtime"
	"testing"
)

func TestRelationships(t *testing.T) {
	c, err := NewContext()
	if err != nil {
		t.Fatal(err)
	}
	if err = c.ReadFromFile(os.Getenv("HEIF_TEST_RELATIONS")); err != nil {
		t.Fatal(err)
	}
	h, err := c.GetPrimaryImageHandle()
	if err != nil {
		t.Fatal(err)
	}
	depths, thumbnails := h.GetListOfDepthImageIDs(), h.GetListOfThumbnailIDs()
	if !h.HasDepthImage() || len(depths) != 1 || len(thumbnails) != 1 {
		t.Fatal("relationships", depths, thumbnails)
	}
	depth, err := h.GetDepthImageHandle(depths[0])
	if err != nil || depth.GetWidth() == 0 {
		t.Fatal("depth", err)
	}
	thumb, err := h.GetThumbnail(thumbnails[0])
	if err != nil || thumb.GetWidth() >= h.GetWidth() {
		t.Fatal("thumbnail", err)
	}
}

func TestInterop(t *testing.T) {
	check := func(err error) {
		t.Helper()
		if err != nil {
			t.Fatal(err)
		}
	}
	c, err := NewContext()
	check(err)
	if err := c.ReadFromMemory([]byte("not a container")); err == nil || err.Error() == "" {
		t.Fatal("invalid input")
	}
	img, err := NewImage(16, 16, ColorspaceRGB, Chroma444)
	check(err)
	for _, ch := range []Channel{ChannelR, ChannelG, ChannelB} {
		plane, err := img.NewPlane(ch, 16, 16, 8)
		check(err)
		if plane.Stride < 16 {
			t.Fatal("short stride")
		}
	}
	if _, err := NewEncodingOptions(); err != nil {
		t.Fatal(err)
	}
	for _, codec := range []Compression{CompressionHEVC, CompressionAV1} {
		e, err := c.NewEncoder(codec)
		check(err)
		if e.Name() == "" || e.ID() == "" {
			t.Fatal("encoder descriptor")
		}
		check(e.SetQuality(75))
		check(e.SetLossless(LosslessModeDisabled))
		check(e.SetLoggingLevel(LoggingLevelNone))
		source := image.NewRGBA(image.Rect(0, 0, 64, 64))
		for y := 0; y < 64; y++ {
			for x := 0; x < 64; x++ {
				source.SetRGBA(x, y, color.RGBA{uint8(x), uint8(2 * y), 37, 255})
			}
		}
		out, err := EncodeFromImage(source, codec, 75, LosslessModeDisabled, LoggingLevelNone)
		check(err)
		path := filepath.Join(t.TempDir(), "image.heif")
		check(out.WriteToFile(path))
		b, err := os.ReadFile(path)
		check(err)
		ctx, err := NewContext()
		check(err)
		check(ctx.ReadFromMemory(b))
		id, err := ctx.GetPrimaryImageID()
		check(err)
		if ctx.GetNumberOfTopLevelImages() != 1 || !ctx.IsTopLevelImageID(id) || ctx.GetListOfTopLevelImageIDs()[0] != id {
			t.Fatal("item IDs")
		}
		primary, err := ctx.GetPrimaryImageHandle()
		check(err)
		h, err := ctx.GetImageHandle(id)
		check(err)
		if !primary.IsPrimaryImage() || h.GetWidth() != 64 || h.GetHeight() != 64 || h.HasDepthImage() {
			t.Fatal("image handle")
		}
		if h.GetNumberOfThumbnails() != 0 || h.GetNumberOfDepthImages() != 0 {
			t.Fatal("unexpected relationships")
		}
		if len(h.GetListOfDepthImageIDs())+len(h.GetListOfThumbnailIDs()) != 0 {
			t.Fatal("unexpected IDs")
		}
		opts, err := NewDecodingOptions()
		check(err)
		decoded, err := h.DecodeImage(ColorspaceRGB, ChromaInterleavedRGBA, opts)
		check(err)
		if decoded.GetColorspace() != ColorspaceRGB || decoded.GetChromaFormat() != ChromaInterleavedRGBA {
			t.Fatal("format")
		}
		ch := Channel(ChannelInterleaved)
		if decoded.GetWidth(ch) != 64 || decoded.GetHeight(ch) != 64 || decoded.GetBitsPerPixel(ch) != 32 || decoded.GetBitsPerPixelRange(ch) != 8 {
			t.Fatal("dimensions or depth")
		}
		access, err := decoded.GetPlane(ch)
		check(err)
		if access.Stride < 256 || len(access.Plane) < 64*256 {
			t.Fatal("plane")
		}
		native, err := decoded.GetImage()
		check(err)
		if native.Bounds().Dx() != 64 {
			t.Fatal("result")
		}
		thumb, err := decoded.ScaleImage(32, 32)
		check(err)
		if thumb.GetWidth(ch) != 32 {
			t.Fatal("resize")
		}
	}
}

// Retain only image handles. Context finalization must not invalidate a
// thumbnail or depth image while another goroutine decodes the primary.
func TestHandlesAcrossGC(t *testing.T) {
	open := func() []*ImageHandle {
		c, err := NewContext()
		if err != nil {
			t.Fatal(err)
		}
		if err = c.ReadFromFile(os.Getenv("HEIF_TEST_RELATIONS")); err != nil {
			t.Fatal(err)
		}
		h, err := c.GetPrimaryImageHandle()
		if err != nil {
			t.Fatal(err)
		}
		depths, thumbs := h.GetListOfDepthImageIDs(), h.GetListOfThumbnailIDs()
		if len(depths) != 1 || len(thumbs) != 1 {
			t.Fatal("missing auxiliaries")
		}
		d, err := h.GetDepthImageHandle(depths[0])
		if err != nil {
			t.Fatal(err)
		}
		th, err := h.GetThumbnail(thumbs[0])
		if err != nil {
			t.Fatal(err)
		}
		return []*ImageHandle{h, d, th}
	}
	handles := open()
	runtime.GC()
	for round := 0; round < 3; round++ {
		done := make(chan struct{}, len(handles))
		for _, h := range handles {
			go func(h *ImageHandle) {
				defer func() { done <- struct{}{} }()
				img, err := h.DecodeImage(ColorspaceRGB, ChromaInterleavedRGBA, nil)
				if err != nil {
					t.Error(err)
					return
				}
				if img.GetWidth(ChannelInterleaved) != h.GetWidth() || img.GetHeight(ChannelInterleaved) != h.GetHeight() {
					t.Error("decoded dimensions changed")
				}
			}(h)
		}
		runtime.GC()
		for range handles {
			<-done
		}
	}
}
