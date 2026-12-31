// SPDX-License-Identifier: LGPL-3.0-or-later
// Run without modification against the two libheif.js factories and Node-API.
'use strict'

async function verifyBindings(api, read, manifest, native, candidate) {
    const check = (ok, ...args) => { if (!ok) throw new Error(JSON.stringify(args)) }
    const hash = async bytes => Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)))
        .map(x => x.toString(16).padStart(2, '0')).join('')
    const version = api.heif_get_version()
    check(version === '1.23.7', version)
    const plain = await read('plain')
    const ctx = api.heif_context_alloc()
    const ok = api.heif_context_read_from_memory(ctx, plain)
    check(ok.code === api.heif_error_Ok && typeof ok.message === 'string', ok)
    const called = new Set()
    for (const [what, group, name, value] of manifest) {
        if (what === 'field') check(Object.hasOwn(ok, name), name)
        if (what === 'type' && !native && name !== 'heif_error') check(api[name], name)
        if (what === 'constant') {
            const item = api[group][name]
            check(item && item.value === value, name, item?.value, value)
            if (['heif_error_code', 'heif_suberror_code', 'heif_compression_format',
                 'heif_chroma', 'heif_colorspace', 'heif_channel'].includes(group)) {
                check(api[name] === item, group, name)
            }
        }
        if (what === 'call') {
            const obj = ['Module', 'Embind'].includes(group) ? api : api[group].prototype
            const fn = obj[name]
            check(typeof fn === 'function', group, name)
            if (name !== 'constructor') {
                obj[name] = function(...args) {
                    called.add(group + '.' + name)
                    return fn.apply(this, args)
                }
            }
        }
    }
    for (const [key, n] of [['major', 1], ['minor', 23], ['maintenance', 7]]) {
        const name = 'heif_get_version_number_' + key
        check(api[name]() === n && (native || api['_' + name]() === n), name)
    }
    const tag = api.heif_get_version_number()
    check(tag >>> 8 === 0x011707 && api.heif_get_version() === version, tag)
    check(api.fourcc('hvc1') === 0x68766331, 'fourcc')
    const err = api.heif_context_read_from_memory(ctx, plain.subarray(0, 5))
    check(err.code.value !== 0 && err.message.length && typeof err.subcode.value === 'number', err)
    api.heif_context_free(ctx)
    const reader = new api.HeifDecoder()
    check(reader.decode(plain.subarray(0, 5)).length === 0, 'malformed')
    const rows = []
    let releases = 0
    const release = api.heif_image_release
    api.heif_image_release = data => { ++releases; release(data) }
    const display = image => {
        const buffer = typeof ImageData === 'function' ? new ImageData(image.get_width(), image.get_height())
            : {data: new Uint8ClampedArray(image.get_width() * image.get_height() * 4)}
        let sync = true, count = 0
        const result = new Promise((resolve, reject) => {
            const t = setTimeout(() => reject(new Error('missing display callback')), 15000)
            image.display(buffer, out => {
                try {
                    check(!sync && ++count === 1 && (out === null || out === buffer), 'callback', count)
                    clearTimeout(t)
                    resolve(out)
                } catch (e) { reject(e) }
            })
        })
        sync = false
        return result
    }
    for (const name of ['plain', 'alpha', 'prem', 'album', 'tiles', 'colour', 'crop']) {
        const bytes = await read(name)
        const kind = api.heif_check_filetype(bytes)
        check(kind === api.heif_js_check_filetype(bytes), 'filetype', name)
        const decoder = new api.HeifDecoder()
        const images = decoder.decode(bytes)
        const context = decoder.decoder
        check(images.length === (name === 'album' ? 2 : 1), name, images.length)
        if (!native) check(context instanceof api.heif_context, 'context')
        const ids = api.heif_context_get_list_of_top_level_image_IDs(context)
        check(ids.length === api.heif_context_get_number_of_top_level_images(context) &&
            ids.length === images.length && ids.join() === api.heif_js_context_get_list_of_top_level_image_IDs(context).join(), name, ids)
        const all = api.heif_context_get_list_of_item_IDs(context)
        check(all.length === api.heif_context_get_number_of_items(context), name, all)
        const items = all.map(id => [id, api.heif_item_get_item_type(context, id),
            api.heif_item_get_mime_item_content_type(context, id),
            api.heif_item_get_mime_item_content_encoding(context, id),
            api.heif_item_get_uri_item_uri_type(context, id), api.heif_item_get_item_name(context, id),
            Number(api.heif_item_is_item_hidden(context, id))])
        check(items.every(row => row[1].length === 4 && row.slice(2, 6).every(x => typeof x === 'string')), name, items)
        for (const h of [api.heif_context_get_primary_image_handle(context),
                         api.heif_js_context_get_primary_image_handle(context)]) {
            check(api.heif_image_handle_is_primary_image(h), name)
            api.heif_image_handle_release(h)
        }
        const pending = []
        for (const [i, img] of images.entries()) {
            const id = ids[i]
            check(img instanceof api.HeifImage && (native || img.handle instanceof api.heif_image_handle), id)
            const clone = new api.HeifImage(api.heif_context_get_image_handle(context, id))
            const w = img.get_width(), h = img.get_height()
            const alpha = img.has_alpha_channel(), prem = img.is_premultiplied_alpha()
            check(w === clone.get_width() && h === clone.get_height() && img.is_primary() === clone.is_primary(), id, w, h)
            check(img.is_primary() === (name !== 'album' || id === 5), name, id)
            check(alpha === ['alpha', 'prem'].includes(name) && prem === (name === 'prem'), name, alpha, prem)
            clone.free()
            clone.free()
            const yuv = api.heif_js_decode_image2(img.handle, api.heif_colorspace_YCbCr, api.heif_chroma_420)
            check(yuv.image && (native || yuv.image instanceof api.heif_image), name, yuv.message)
            check(yuv.width === w && yuv.height === h && yuv.channels.length === 3 + Number(alpha), name, w, h)
            const planes = []
            for (const p of yuv.channels) {
                const n = p.width * Math.ceil(p.bits_per_pixel / 8)
                const visible = new Uint8Array(n * p.height)
                check(n <= p.stride && p.data.length >= p.stride * p.height, name, p.width, p.stride)
                if (candidate) check(p.data.length === p.stride * p.height, 'chroma view', name)
                for (let y = 0; y < p.height; y++)
                    visible.set(p.data.subarray(y * p.stride, y * p.stride + n), n * y)
                planes.push([p.id.value, p.width, p.height, p.bits_per_pixel, await hash(visible)])
            }
            api.heif_image_release(yuv.image)
            const record = {name, id, w, h, primary: img.is_primary(), alpha, prem, planes, items}
            rows.push(record)
            pending.push([img, record])
        }
        // Both callbacks run after rebind/free. Keep the handles independent.
        const before = releases
        for (const item of pending) item.push(display(item[0]))
        const [replacement] = decoder.decode(plain)
        replacement.free()
        api.heif_context_free(decoder.decoder)
        for (const [img, record, displayed] of pending) {
            const out = await displayed
            check(out && out.data.some(x => x), record.name, 'display')
            record.rgba = await hash(out.data)
            img.free()
            img.free()
        }
        check(releases - before === pending.length, name, releases, before)
    }
    const [invalid] = reader.decode(await read('broken'))
    const before = releases
    check(invalid && await display(invalid) === null && releases === before, 'error callback')
    invalid.free()
    const [retry] = reader.decode(plain)
    check(await hash((await display(retry)).data) === rows[0].rgba, 'retry')
    retry.free()
    let av1 = 'native'
    if (!native) {
        const [optional] = reader.decode(await read('av1'))
        check(optional, 'AV1 file directory')
        const bad = api.heif_js_decode_image2(optional.handle, api.heif_colorspace_RGB, api.heif_chroma_interleaved_RGBA)
        check(bad.code?.value && bad.message.length && await display(optional) === null, 'AV1 backend', bad.code?.value)
        av1 = bad.code.value + '/' + bad.subcode.value
        optional.free()
    }
    api.heif_context_free(reader.decoder)
    for (const [what, group, name] of manifest) {
        if (what === 'call' && name !== 'constructor') check(called.has(group + '.' + name), 'not exercised', group, name)
    }
    return {version, tag, entries: manifest.length, releases, av1, rows}
}

if (typeof module !== 'undefined') module.exports = verifyBindings
