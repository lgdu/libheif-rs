// SPDX-License-Identifier: LGPL-3.0-or-later
use crate::{Error, NULL, context::Context, error, guarded, heif_error_success};
use std::ffi::{CStr, OsStr, c_char, c_void};

#[repr(C)]
#[derive(Default)]
pub(crate) struct Writer {
    pub(crate) writer_api_version: i32,
    pub(crate) write:
        Option<unsafe extern "C" fn(*mut Context, *const c_void, usize, *mut c_void) -> Error>,
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_write(
    ctx: *mut Context,
    writer: *const Writer,
    userdata: *mut c_void,
) -> Error {
    let mut status = heif_error_success;
    let result = guarded(|| {
        // SAFETY: v1 starts with a signed version, the only field read for other versions.
        if writer.is_null() || ctx.is_null() {
            return Err(NULL);
        }
        // SAFETY: the common prefix is readable for every writer.
        if unsafe { (*writer).writer_api_version } != 1 {
            return Err(error(5, 2004, c"Unsupported writer version"));
        }
        // SAFETY: a v1 structure includes the function pointer. Snapshot the
        // input so no context or writer borrow crosses the foreign call.
        let (callback, output) = unsafe { ((*writer).write.ok_or(NULL)?, (*ctx).output()?) };
        let bytes = output.as_ref();
        // SAFETY: caller supplies the function and userdata. Bytes stay live
        // until the synchronous callback returns.
        status = unsafe { callback(ctx, bytes.as_ptr().cast(), bytes.len(), userdata) };
        if status.message.is_null() {
            if status.code != 0 {
                return Err(NULL);
            }
            status.message = heif_error_success.message;
        }
        Ok(())
    });
    if result.code == 0 { status } else { result }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn heif_context_write_to_file(ctx: *mut Context, path: *const c_char) -> Error {
    guarded(|| {
        if path.is_null() {
            return Err(NULL);
        }
        // SAFETY: the path is a caller-owned, terminated filename.
        let name = unsafe { CStr::from_ptr(path) };
        let failure = error(9, 5000, c"Cannot write output file");
        #[cfg(unix)]
        let path = {
            use std::os::unix::ffi::OsStrExt;
            OsStr::from_bytes(name.to_bytes())
        };
        #[cfg(not(unix))]
        let path = OsStr::new(name.to_str().map_err(|_| failure)?);
        // SAFETY: non-null contexts are live for the duration of the call.
        let ctx = unsafe { ctx.as_ref() }.ok_or(NULL)?;
        let output = ctx.output()?;
        let diagnostic = |open: bool| {
            // The message must survive the call even if the caller releases
            // the filename. Preserve non-UTF-8 paths without lossy conversion.
            let mut detail =
                b"Error during encoding or writing output file: Cannot write output data: "
                    .to_vec();
            detail.extend_from_slice(if open {
                b"Cannot open file '"
            } else {
                b"Cannot write to file '"
            });
            detail.extend_from_slice(name.to_bytes());
            detail.extend_from_slice(if open { b"' for writing" } else { b"'" });
            let message = ctx.string(&detail);
            if message.is_null() {
                failure
            } else {
                Error { message, ..failure }
            }
        };
        use std::io::Write;
        let mut file = std::fs::File::create(path).map_err(|_| diagnostic(true))?;
        file.write_all(output.as_ref())
            .map_err(|_| diagnostic(false))
    })
}
