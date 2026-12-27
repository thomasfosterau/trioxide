//! `worker.stdout` and `worker.stderr`, in the programs that name them.

use trioxide_ecma::{self as js, Call, Completion, Object, Value};

/// Adds what makes a stream of what a worker writes, which goes on to the program's own unless
/// it's asked for.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        let create = js::native_method("", 0, |_| {
            let read = js::native_method("read", 0, |_| Ok(Value::Undefined));
            let options = crate::common::object([("read", read)]);
            let class = crate::streams::readable_class()?;
            js::evaluate_new(&class.into(), &[options.into()], "Readable")
        });
        crate::optional::provide_part("worker/stdio".into(), create);
        Object::new()
    });
    Ok(made.into())
}
