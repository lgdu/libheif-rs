// SPDX-License-Identifier: LGPL-3.0-or-later
// Exercise the upstream post.js display timer and await boundary. The bridge
// copies a decoded plane to JS, as the native bindings do for display.
'use strict'
const assert = require('node:assert/strict')
const { createHash } = require('node:crypto')
const { readFileSync } = require('node:fs')
const { setImmediate: turn } = require('node:timers/promises')
const api = require('./libheif.js')()
const decode = api.heif_js_decode_image2
const release = api.heif_image_release
const files = ['1.heif', '4.heif'].map(path => readFileSync(path))

function latch() {
    let open
    const promise = new Promise(resolve => { open = resolve })
    return { promise, open }
}

function display(image) {
    const pixels = new Uint8Array(image.get_width() * image.get_height() * 4)
    let calls = 0
    return new Promise(resolve => image.display({ data: pixels }, result => {
        assert.equal(++calls, 1)
        if (result) assert.equal(result.data, pixels)
        resolve(result && createHash('sha256').update(pixels).digest('hex'))
    }))
}

async function run(index, early) {
    const reader = new api.HeifDecoder()
    const [first] = reader.decode(files[index])
    const expected = await display(first)
    const ready = latch(), resume = latch()
    let retained, releases = 0
    api.heif_js_decode_image2 = async (...args) => {
        const result = decode(...args)
        retained = result.image
        assert.ok(retained)
        ready.open()
        await resume.promise
        return result
    }
    api.heif_image_release = image => {
        if (image === retained) releases++
        release(image)
    }
    const pending = display(first)
    await ready.promise
    // Retire the first handle and context, then decode another codec with
    // the same decoder, all before its first display timer has completed.
    if (early) first.free()
    const other = early ? reader : new api.HeifDecoder()
    const [next] = other.decode(files[1 - index])
    api.heif_js_decode_image2 = decode
    global.gc()
    const otherHash = await display(next)
    assert.ok(otherHash)
    assert.equal(releases, 0)
    resume.open()
    assert.equal(await pending, expected)
    assert.equal(releases, 1)
    api.heif_image_release = release
    first.free()
    first.free()
    if (!early) api.heif_context_free(reader.decoder)

    // An empty asynchronous decode result must notify the consumer once
    // and leave the handle usable for a later, successful display.
    api.heif_js_decode_image2 = async () => null
    assert.equal(await display(next), null)
    const status = []
    api.heif_js_decode_image2 = (...args) => {
        const image = decode(...args)
        status.push(image.code ? Number(image.code) + '/' + Number(image.subcode) : 'ok')
        return image
    }
    const [a, b] = await Promise.all([display(next), display(next)])
    api.heif_js_decode_image2 = decode
    for (const [i, result] of [a, b].entries()) {
        // Report the upstream resource error separately. The Rust provider
        // must complete every retry, even after its first context was freed.
        if (result === null) {
            assert.equal(process.argv[2], 'lib')
            assert.equal(status[i], '6/1000')
        } else {
            assert.equal(result, otherHash)
            assert.equal(status[i], 'ok')
        }
    }
    next.free()
    api.heif_context_free(other.decoder)
    await turn()
    console.log(['lifetime', index, early ? 'early' : 'held', releases, expected, otherHash, ...status].join(','))
}

const deadline = setTimeout(() => { throw new Error('missing display callback') }, 30000)
async function replay() {
    for (const early of [false, true]) for (const index of [0, 1]) await run(index, early)
}

replay().then(() => clearTimeout(deadline), e => {
    clearTimeout(deadline)
    console.error(e)
    process.exitCode = 1
})
