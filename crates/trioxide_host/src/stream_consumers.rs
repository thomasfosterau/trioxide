//! `node:stream/consumers`, which reads all that a stream or another iterable has.

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Coroutine, Object, StatementCompletion, Value,
};

use crate::{buffer, functions::is_function, streams::iterate::each};

/// Adds the bytes of a chunk, which may be text, bytes, a `Blob` or anything else, as text.
async fn add_chunk(
    coroutine: &Coroutine,
    bytes: &mut Vec<u8>,
    mut chunk: Value,
) -> StatementCompletion {
    let is_blob = js::with_bytes(&chunk, |_| ()).is_none()
        && chunk.as_object().is_some()
        && is_function(&js::get_v_at(&chunk, js::site!("arrayBuffer"))?);
    if is_blob {
        chunk = coroutine
            .await_value(
                js::Method::member(&chunk, js::site!("arrayBuffer"))?.call(&[], "arrayBuffer")?,
            )
            .await?;
    }
    if js::with_bytes(&chunk, |it| bytes.extend_from_slice(it)).is_none() {
        bytes.extend_from_slice(js::to_string(&chunk)?.to_string().as_bytes());
    }
    Ok(())
}

/// Runs `finish` with all bytes of a stream. The result is a promise.
fn with_bytes(call: &Call<'_>, finish: fn(Vec<u8>) -> Completion) -> Completion {
    let stream = call.argument(0);
    js::async_function_start(move |coroutine| async move {
        let mut bytes = Vec::new();
        let chunks = each(&coroutine, &stream, async |chunk| {
            add_chunk(&coroutine, &mut bytes, chunk).await
        });
        js::keeping(&coroutine, chunks, js::variables![stream]).await?;
        Ok(finish(bytes)?)
    })
}

/// Runs `finish` with all text of a stream.
fn with_text(call: &Call<'_>, finish: fn(Value) -> Completion) -> Completion {
    let stream = call.argument(0);
    js::async_function_start(move |coroutine| async move {
        let class = js::host_global_at(js::site!("TextDecoder"))?;
        let decoder = js::evaluate_new(&class, &[], "TextDecoder")?;
        let mut text = js::text!("");
        let chunks = each(&coroutine, &stream, async |chunk| {
            let part = if let Value::String(chunk) = chunk {
                chunk
            } else {
                let keys = js::literal![js::key!("stream")];
                let options = js::object_literal(keys, [true.into()]);
                js::to_string(
                    &js::Method::member(&decoder, js::site!("decode"))?
                        .call(&[chunk, options.into()], "decode")?,
                )?
            };
            text = js::appended(
                std::mem::replace(&mut text, js::text!("")),
                &[js::Part::text(&part)],
            )?;
            Ok(())
        });
        js::keeping(&coroutine, chunks, js::variables![stream, decoder]).await?;
        let rest = js::to_string(
            &js::Method::member(&decoder, js::site!("decode"))?.call(&[], "decode")?,
        )?;
        Ok(finish(
            js::appended(text, &[js::Part::text(&rest)])?.into(),
        )?)
    })
}

/// `node:stream/consumers`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let exports = Object::new();
        for (name, code) in [
            (
                "arrayBuffer",
                (|call| with_bytes(call, |it| Ok(js::array_buffer(it)))) as js::Code,
            ),
            ("blob", |call| {
                with_bytes(call, |bytes| {
                    let class = js::host_global_at(js::site!("Blob"))?;
                    let parts = js::create_array_from_list(vec![buffer::create(bytes)]);
                    js::evaluate_new(&class, &[parts.into()], "Blob")
                })
            }),
            ("buffer", |call| {
                with_bytes(call, |it| Ok(buffer::create(it)))
            }),
            ("text", |call| with_text(call, Ok)),
            ("json", |call| {
                with_text(call, |text| {
                    let json = js::host_global_at(js::site!("JSON"))?;
                    js::Method::member(&json, js::site!("parse"))?.call(&[text], "parse")
                })
            }),
        ] {
            exports.define_value(name, js::native_method(name, 1, code), Attributes::ALL);
        }
        exports
    });
    Ok(exports.into())
}
