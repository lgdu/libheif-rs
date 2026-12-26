// SPDX-License-Identifier: LGPL-3.0-or-later
const assert = require('node:assert/strict')
const fs = require('node:fs')
const crypto = require('node:crypto')
const api = require('./libheif.js')()

async function test(file) {
    const buffer = fs.readFileSync(file)
    assert.equal(api.heif_get_version(), '1.23.7')
    assert.equal(api.heif_check_filetype(buffer), api.heif_js_check_filetype(buffer))
    const decoder = new api.HeifDecoder()
    const images = decoder.decode(buffer)
    assert.equal(images.length, 1)
    const ctx = decoder.decoder
    assert.equal(api.heif_context_get_number_of_top_level_images(ctx), 1)
    const ids = api.heif_context_get_list_of_top_level_image_IDs(ctx)
    const all = api.heif_context_get_list_of_item_IDs(ctx)
    assert.equal(all.length, api.heif_context_get_number_of_items(ctx))
    for (const id of all) {
        assert.equal(api.heif_item_get_item_type(ctx, id).length, 4)
        for (const key of ['mime_item_content_type', 'mime_item_content_encoding', 'uri_item_uri_type', 'item_name']) {
            assert.equal(typeof api['heif_item_get_' + key](ctx, id), 'string')
        }
        assert.equal(typeof api.heif_item_is_item_hidden(ctx, id), 'number')
    }
    assert.equal(api.fourcc('av01'), 0x61763031)
    for (const h of [api.heif_context_get_primary_image_handle(ctx), api.heif_context_get_image_handle(ctx, ids[0]),
        api.heif_js_context_get_primary_image_handle(ctx)]) {
        assert.equal(api.heif_image_handle_get_width(h), 64)
        api.heif_image_handle_release(h)
        assert.throws(() => api.heif_image_handle_get_width(h))
    }
    const image = images[0]
    assert(image.is_primary() && !image.has_alpha_channel() && !image.is_premultiplied_alpha())
    assert.equal(image.get_height(), 64)
    const yuv = api.heif_js_decode_image2(image.handle, 0, 1)
    assert.equal(yuv.channels.length, 3)
    assert.equal(yuv.channels[1].height, 32)
    api.heif_image_release(yuv.image)
    const result = await new Promise(resolve => image.display({data: new Uint8Array(64 * 64 * 4)}, resolve))
    console.log(api.heif_item_get_item_type(ctx, ids[0]), crypto.createHash('sha256').update(result.data).digest('hex'))
    assert(result.data[3] === 255)
    image.free()
    api.heif_context_free(ctx)
}
Promise.all(process.argv.slice(2).map(test)).catch(e => { console.error(e); process.exitCode = 1 })
