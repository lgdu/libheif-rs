// SPDX-License-Identifier: LGPL-3.0-or-later
'use strict'
async function verifyLifetime(api, read) {
    const check = ok => { if (!ok) throw new Error('Embind ownership') }
    const bytes = await read('album')
    const ctx = api.heif_context_alloc()
    check(api.heif_context_read_from_memory(ctx, bytes).code === api.heif_error_Ok)
    bytes.fill(0)
    const owner = ctx.clone()
    api.heif_context_free(ctx)
    check(ctx.isDeleted() && !owner.isDeleted())
    const handle = api.heif_context_get_primary_image_handle(owner)
    owner.delete()
    const retained = handle.clone()
    api.heif_image_handle_release(handle)
    api.heif_image_handle_release(handle)
    check(handle.isDeleted() && api.heif_image_handle_get_width(retained) === 40)
    let caught = false
    try { api.heif_image_handle_get_width(handle) } catch { caught = true }
    check(caught)
    const decoded = api.heif_js_decode_image2(retained, api.heif_colorspace_YCbCr, api.heif_chroma_420)
    const pixels = decoded.image.clone()
    api.heif_image_release(decoded.image)
    retained.delete()
    check(decoded.image.isDeleted() && !pixels.isDeleted() && decoded.channels[0].data.some(x => x))
    pixels.delete()
    const reader = new api.HeifDecoder()
    const [early] = reader.decode(await read('plain'))
    let calls = 0
    const p = new Promise(resolve => early.display({data: new Uint8Array(64 * 64 * 4)}, output => {
        ++calls
        resolve(output)
    }))
    early.free()
    check(await p === null)
    api.heif_context_free(reader.decoder)
    await new Promise(resolve => setTimeout(resolve, 1))
    check(calls === 1)
    return 'pass'
}
if (typeof module !== 'undefined') module.exports = verifyLifetime
