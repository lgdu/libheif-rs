// SPDX-License-Identifier: LGPL-3.0-or-later
const assert = require('node:assert/strict')
const fs = require('node:fs')
const api = require('./libheif.js')()

// The display callbacks run on the next turn, after the decoder replaced its
// context. Releasing the sibling image must not affect the retained handle.
async function check(path, primary) {
    const bytes = fs.readFileSync(path)
    const decoder = new api.HeifDecoder()
    const pending = []
    for (const index of [0, 1]) {
        const images = decoder.decode(bytes)
        assert.equal(images.length, 2)
        assert.deepEqual(images.map(x => x.is_primary()), [primary === 0, primary === 1])
        const image = images[index]
        const width = index ? 96 : 64
        assert.equal(image.get_width(), width)
        assert.equal(image.get_height(), 64)
        const output = {data: new Uint8Array(width * 64 * 4)}
        pending.push(new Promise(resolve => image.display(output, resolve)).then(result => {
            assert.equal(result, output)
            assert.equal(result.data[3], 255)
            let hash = 14695981039346656037n
            for (const byte of result.data)
                hash = BigInt.asUintN(64, (hash ^ BigInt(byte)) * 1099511628211n)
            image.free()
            return hash.toString(16).padStart(16, '0')
        }))
        images[1 - index].free()
    }
    api.heif_context_free(decoder.decoder)
    console.log((await Promise.all(pending)).join(','))
}
check(process.argv[2], Number(process.argv[3])).catch(e => { console.error(e); process.exitCode = 1 })
