//! The reporter that writes a character for each test.

use trioxide_ecma::{self as js, Call, Completion, Value};

use super::{
    Events,
    format::{Colors, Place, format_test},
};
use crate::{access::get, common::process};

/// How many characters are on a line.
fn line_length() -> Completion<f64> {
    let columns = get!(&get!(&process()?, "stdout"), "columns");
    if columns.is_nullish() {
        return Ok(20.0);
    }
    Ok(js::to_number(&columns)?.max(20.0))
}

/// `dot(source)`.
pub(super) fn report(call: &Call<'_>) -> Completion {
    let source = call.argument(0);
    js::async_generator(|own| async move {
        let colors = Colors::get()?;
        let (mut count, mut columns) = (0.0, line_length()?);
        let mut failed = Vec::new();
        let mut events = Events::of(&source)?;
        while let Some(event) = events.next(&own).await? {
            let mark = match event.kind.as_str() {
                "test:pass" => format!("{}.{}", colors.green, colors.reset),
                "test:fail" => {
                    failed.push(event.data);
                    format!("{}X{}", colors.red, colors.reset)
                }
                _ => continue,
            };
            events.write(&own, mark).await?;
            count += 1.0;
            if js::same_value_zero(&count.into(), &columns.into()) {
                events.write(&own, "\n".into()).await?;
                columns = line_length()?;
                count = 0.0;
            }
        }
        own.async_yield_value("\n".into()).await?;
        if !failed.is_empty() {
            let title = format!("\n{}Failed tests:{}\n\n", colors.red, colors.white);
            own.async_yield_value(title.into()).await?;
            for test in failed {
                let text = format_test("test:fail", &test, &Place::default())?;
                own.async_yield_value(text.into()).await?;
            }
        }
        Ok(Value::Undefined)
    })
}
