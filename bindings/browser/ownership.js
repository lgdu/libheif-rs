// SPDX-License-Identifier: LGPL-3.0-or-later
// Share Embind's reference count between the explicit C release functions,
// HeifImage.free() in the original post.js, and clones retained by the caller.
for (const [release, type] of [
    ['heif_context_free', 'heif_context'],
    ['heif_image_handle_release', 'heif_image_handle'],
    ['heif_image_release', 'heif_image']
]) {
    Module[release] = obj => {
        if (obj == null) return
        if (!(obj instanceof Module[type])) throw new TypeError(type)
        if (!obj.isDeleted()) obj.delete()
    }
}

// A queued display can outlive a handle. Let the original post.js notify
// the consumer with null, including when free() ran before the timer fired.
const decodeBound = Module.heif_js_decode_image2
Module.heif_js_decode_image2 = (handle, cs, chroma) =>
    !handle || handle.isDeleted() ? null : decodeBound(handle, cs, chroma)
